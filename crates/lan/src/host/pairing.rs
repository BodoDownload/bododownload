//! Device enrollment, renewal and revocation. All peer changes use the same lock.
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::{rejection::JsonRejection, ConnectInfo, Request, State};
use axum::http::{header, HeaderMap};
use axum::middleware::Next;
use axum::response::Response;
use axum::Json;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use sha2::{Digest, Sha256};

use super::http::{json_body, Failure};
use super::store::{read_store, save_store, Store, StoredPeer, MAX_PEERS};
use super::{Host, HostState};
use crate::{LanError, PairRequest, PairResponse, PairedDevice, PairedPeer, PairingInvite};

const INVITE_LIFETIME: Duration = Duration::from_secs(120);
const TOKEN_LENGTH: usize = 43;

type Known = Box<dyn FnOnce(&PairingInvite) -> Option<PairedDevice> + Send>;
type OnPaired = Box<dyn FnOnce(&str, Option<PairedDevice>) -> Result<(), LanError> + Send>;

struct PairBack {
    known: Known,
    on_paired: OnPaired,
}

struct PendingInvite {
    peer_id: String,
    accepted: Arc<OnceLock<String>>,
    expected_ip: Option<Ipv4Addr>,
    pair_back: Option<PairBack>,
    digest: [u8; 32],
    expires: Instant,
    allow_copy: bool,
}

pub(super) struct PairingState {
    store: Store,
    invite: Option<PendingInvite>,
}

impl PairingState {
    pub(super) fn new(store: Store) -> Self {
        Self {
            store,
            invite: None,
        }
    }

    pub(super) fn expire(&mut self, now: Instant) {
        self.invite.take_if(|invite| invite.expires <= now);
    }

    pub(super) fn peer_digests(&self) -> impl Iterator<Item = &[u8; 32]> {
        self.store.peers.iter().map(|record| &record.token_digest)
    }

    fn peer(&self, credential: Credential) -> Option<&PairedPeer> {
        self.store
            .peers
            .iter()
            .find(|record| record.token_digest == credential.0)
            .map(|record| &record.peer)
    }

    pub(super) fn permits_copy(&self, credential: Credential) -> bool {
        self.peer(credential).is_some_and(|peer| peer.allow_copy)
    }
}

impl Host {
    pub fn invite(&self, allow_copy: bool) -> Result<PairingInvite, LanError> {
        self.create_invite(allow_copy, None, None, None)
            .map(|issued| issued.invite)
    }

    /// A return code can only be used by the device whose code was scanned.
    pub fn return_invite(
        &self,
        ip: Ipv4Addr,
        local_peer: Option<&str>,
    ) -> Result<crate::IssuedInvite, LanError> {
        self.create_invite(false, None, Some(ip), local_peer)
    }

    /// Notify the local app after pairing, including a destination if both devices agreed.
    pub fn invite_with_return(
        &self,
        allow_copy: bool,
        on_paired: impl FnOnce(&str, Option<PairedDevice>) -> Result<(), LanError> + Send + 'static,
    ) -> Result<PairingInvite, LanError> {
        self.invite_with_known_return(allow_copy, |_| None, on_paired)
    }

    /// Like `invite_with_return`, but a device we can already send to keeps its
    /// pairing and earlier downloads. `known` finds the saved device for its code.
    pub fn invite_with_known_return(
        &self,
        allow_copy: bool,
        known: impl FnOnce(&PairingInvite) -> Option<PairedDevice> + Send + 'static,
        on_paired: impl FnOnce(&str, Option<PairedDevice>) -> Result<(), LanError> + Send + 'static,
    ) -> Result<PairingInvite, LanError> {
        let pair_back = PairBack {
            known: Box::new(known),
            on_paired: Box::new(on_paired),
        };
        self.create_invite(allow_copy, Some(pair_back), None, None)
            .map(|issued| issued.invite)
    }

    fn create_invite(
        &self,
        allow_copy: bool,
        pair_back: Option<PairBack>,
        expected_ip: Option<Ipv4Addr>,
        local_peer: Option<&str>,
    ) -> Result<crate::IssuedInvite, LanError> {
        if self.task.is_finished() {
            return Err(LanError::Unavailable);
        }
        let token = new_token()?;
        let mut state = self
            .state
            .pairing
            .lock()
            .map_err(|_| LanError::Unavailable)?;
        let peer_id = local_peer
            .filter(|id| {
                state
                    .store
                    .peers
                    .iter()
                    .any(|record| record.peer.peer_id == *id)
            })
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let accepted = Arc::new(OnceLock::new());
        state.invite = Some(PendingInvite {
            peer_id,
            accepted: accepted.clone(),
            expected_ip,
            pair_back,
            digest: token_digest(&token),
            expires: Instant::now() + INVITE_LIFETIME,
            allow_copy,
        });
        Ok(crate::IssuedInvite {
            accepted,
            invite: PairingInvite {
                address: self.address,
                certificate_ip: (state.store.identity.ip != *self.address.ip())
                    .then_some(state.store.identity.ip),
                certificate: state.store.identity.certificate.clone(),
                token,
            },
        })
    }

    pub fn peers(&self) -> Result<Vec<PairedPeer>, LanError> {
        let state = self
            .state
            .pairing
            .lock()
            .map_err(|_| LanError::Unavailable)?;
        Ok(state
            .store
            .peers
            .iter()
            .map(|record| record.peer.clone())
            .collect())
    }

    /// Manage saved grants without starting a listener or changing our identity.
    pub fn saved_peers(directory: &Path) -> Result<Vec<PairedPeer>, LanError> {
        if !directory.try_exists()? {
            return Ok(Vec::new());
        }
        let (_, store, _lock) = read_store(directory)?;
        Ok(store
            .into_iter()
            .flat_map(|s| s.peers)
            .map(|record| record.peer)
            .collect())
    }

    pub fn revoke_saved(directory: &Path, peer_id: &str) -> Result<bool, LanError> {
        let (path, store, _lock) = read_store(directory)?;
        let Some(mut store) = store else {
            return Ok(false);
        };
        store.revoke(&path, peer_id)
    }

    pub fn revoke(&self, peer_id: &str) -> Result<bool, LanError> {
        let mut state = self
            .state
            .pairing
            .lock()
            .map_err(|_| LanError::Unavailable)?;
        if !state.store.revoke(&self.state.state_path, peer_id)? {
            return Ok(false);
        }
        self.state.copies.remove(peer_id)?;
        Ok(true)
    }
}

fn authorization(headers: &HeaderMap) -> Option<[u8; 32]> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .filter(|token| token.len() == TOKEN_LENGTH)
        .map(token_digest)
}

// Re-pairing intentionally preserves the peer ID for existing downloads.
// In-flight file access must still be tied to the exact authorized session.
#[derive(Clone, Copy)]
pub(super) struct Credential([u8; 32]);

impl Credential {
    pub(super) fn verify(self, state: &HostState) -> io::Result<()> {
        if state
            .pairing
            .lock()
            .is_ok_and(|pairing| pairing.peer(self).is_some())
        {
            Ok(())
        } else {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
    }
}

pub(super) async fn authenticate(
    State(state): State<Arc<HostState>>,
    mut request: Request,
    next: Next,
) -> Result<Response, Failure> {
    let credential = Credential(authorization(request.headers()).ok_or(LanError::Unauthorized)?);
    let peer = state
        .pairing
        .lock()
        .map_err(|_| LanError::Unavailable)?
        .peer(credential)
        .cloned()
        .ok_or(LanError::Unauthorized)?;
    request.extensions_mut().insert(peer);
    request.extensions_mut().insert(credential);
    Ok(next.run(request).await)
}

pub(super) async fn pair(
    State(state): State<Arc<HostState>>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    request: Result<Json<PairRequest>, JsonRejection>,
) -> Result<Json<PairResponse>, Failure> {
    let request = json_body(request)?;
    let (mut response, pair_back) = accept_pair(&state, &request, source, authorization(&headers))?;
    if let Some(PairBack { known, on_paired }) = pair_back {
        // Only call back the device that presented the code. A failed return
        // path must leave the original direction usable.
        let mut back = None;
        if let Some(invite) = request
            .return_invite
            .filter(|i| source.ip() == *i.address.ip())
        {
            let previous = known(&invite);
            let name = state.device_name.clone();
            let connect = crate::pair_with_return(invite, name, None, previous.as_ref());
            if let Ok(Ok(mut device)) = tokio::time::timeout(Duration::from_secs(8), connect).await
            {
                device.local_peer_id = Some(response.peer_id.clone());
                back = Some(device);
            }
        }
        let offered = back.is_some();
        response.paired_back = on_paired(&response.peer_id, back).is_ok() && offered;
    }
    Ok(Json(response))
}

// Persist and consume the invitation before doing any network work. Never hold
// the pairing mutex while the other device is handling its own pairing request.
fn accept_pair(
    state: &HostState,
    request: &PairRequest,
    source: SocketAddr,
    previous: Option<[u8; 32]>,
) -> Result<(PairResponse, Option<PairBack>), LanError> {
    let device_name = device_name(&request.device_name)?;
    if request.token.len() != TOKEN_LENGTH {
        return Err(LanError::Unauthorized.into());
    }
    let mut pairing = state.pairing.lock().map_err(|_| LanError::Unavailable)?;
    let invite = pairing
        .invite
        .as_ref()
        .filter(|invite| {
            invite.expected_ip.is_none_or(|ip| source.ip() == ip)
                && invite.expires > Instant::now()
                && invite.digest == token_digest(&request.token)
        })
        .ok_or(LanError::Unauthorized)?;
    let peer_id = pairing
        .store
        .peers
        .iter()
        .find(|record| Some(record.token_digest) == previous)
        .map(|record| record.peer.peer_id.clone())
        .unwrap_or_else(|| invite.peer_id.clone());
    // The return code never asks about copies, so it must not change that access.
    let allow_copy = invite.allow_copy
        || invite.expected_ip.is_some()
            && pairing
                .store
                .peers
                .iter()
                .any(|record| record.peer.peer_id == peer_id && record.peer.allow_copy);
    let replaced = invite.peer_id.clone();
    let token = new_token()?;
    let mut updated = pairing.store.clone();
    updated
        .peers
        .retain(|record| ![&peer_id, &replaced].contains(&&record.peer.peer_id));
    if updated.peers.len() >= MAX_PEERS {
        return Err(LanError::Conflict.into());
    }
    updated.peers.push(StoredPeer {
        peer: PairedPeer {
            peer_id: peer_id.clone(),
            device_name: device_name.clone(),
            allow_copy,
        },
        token_digest: token_digest(&token),
    });
    save_store(&state.state_path, &updated)?;
    pairing.store = updated;
    state.copies.remove(&peer_id)?;
    state.copies.remove(&replaced)?;
    let pair_back = pairing.invite.take().and_then(|invite| {
        let _ = invite.accepted.set(peer_id.clone());
        invite.pair_back
    });
    Ok((
        PairResponse {
            paired_back: false,
            peer_id,
            token,
            device_name: state.device_name.clone(),
        },
        pair_back,
    ))
}

pub(super) fn device_name(value: &str) -> Result<String, LanError> {
    let value = value.trim();
    if value.is_empty() || value.len() > 128 || value.chars().any(char::is_control) {
        return Err(LanError::InvalidInput("Enter a device name.".into()));
    }
    Ok(value.to_owned())
}

fn new_token() -> Result<String, LanError> {
    let mut random = [0_u8; 32];
    getrandom::fill(&mut random).map_err(|_| LanError::Unavailable)?;
    Ok(URL_SAFE_NO_PAD.encode(random))
}

fn token_digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

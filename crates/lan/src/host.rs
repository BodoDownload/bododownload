use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as RoutePath, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use axum_server::tls_rustls::{RustlsAcceptor, RustlsConfig};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use bododownload_engine::{AddRequest, Engine};
use fs2::FileExt;
use futures_util::StreamExt;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use tokio_util::io::ReaderStream;

use crate::copies::{self, CopyMatch};
use crate::{
    is_local_address, CopyQuery, KnownCopy, LanError, PairRequest, PairResponse, PairedDevice,
    PairedPeer, PairingInvite, RemoteDownload, RemoteProbe, RemoteRequest, SizeRequest,
    SpaceStatus, SUGGEST_FILENAME,
};

const INVITE_LIFETIME: Duration = Duration::from_secs(120);
const COPY_LIFETIME: Duration = Duration::from_secs(90);
const COPY_CLEANUP_INTERVAL: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const TLS_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_BODY: usize = 32 * 1024;
const MAX_STATE: u64 = 64 * 1024;
const MAX_PEERS: usize = 32;
const TOKEN_LENGTH: usize = 43;

pub struct HostConfig {
    pub bind: SocketAddrV4,
    pub destination: PathBuf,
    pub state_directory: PathBuf,
    pub reserve_bytes: u64,
    pub device_name: String,
}

pub struct Host {
    state: Arc<HostState>,
    address: SocketAddrV4,
    server: axum_server::Handle<SocketAddr>,
    task: JoinHandle<io::Result<()>>,
}

struct HostState {
    engine: Engine,
    accepted: tokio::sync::watch::Sender<()>,
    destination: PathBuf,
    state_path: PathBuf,
    device_name: String,
    reserve_bytes: u64,
    pairing: Mutex<PairingState>,
    copy_grants: Mutex<HashMap<String, CopyGrant>>,
    copy_checks: Semaphore,
    handoff: Semaphore,
    copy_streams: Arc<Semaphore>,
    _store_lock: File,
}

struct PairingState {
    store: Store,
    invite: Option<PendingInvite>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Store {
    identity: TlsIdentity,
    peers: Vec<StoredPeer>,
}

#[derive(Clone, Deserialize, Serialize)]
struct TlsIdentity {
    ip: Ipv4Addr,
    certificate: String,
    private_key: String,
}

#[derive(Clone, Deserialize, Serialize)]
struct StoredPeer {
    peer: PairedPeer,
    token_digest: [u8; 32],
}

type OnPaired = Box<dyn FnOnce(&str, Option<PairedDevice>) -> Result<(), LanError> + Send>;

struct PendingInvite {
    peer_id: String,
    expected_ip: Option<Ipv4Addr>,
    on_paired: Option<OnPaired>,
    digest: [u8; 32],
    expires: Instant,
    allow_copy: bool,
}

struct CopyGrant {
    id: String,
    expires: Instant,
    copy: CopyMatch,
}

impl Host {
    pub async fn start(engine: Engine, config: HostConfig) -> Result<Self, LanError> {
        if !is_local_address(*config.bind.ip()) {
            return Err(LanError::InvalidInput(
                "Choose a local IPv4 address.".into(),
            ));
        }
        let device_name = device_name(&config.device_name)?;
        let destination = config.destination.canonicalize()?;
        engine.available_remote_space(&destination, config.reserve_bytes)?;

        let listener = TcpListener::bind(config.bind)?;
        listener.set_nonblocking(true)?;
        let SocketAddr::V4(address) = listener.local_addr()? else {
            return Err(LanError::Protocol);
        };
        let (state_path, store, lock) = open_store(&config.state_directory, *address.ip())?;
        let tls = store.identity.rustls_config()?;
        let state = Arc::new(HostState {
            engine,
            accepted: tokio::sync::watch::Sender::new(()),
            destination,
            state_path,
            device_name,
            reserve_bytes: config.reserve_bytes,
            pairing: Mutex::new(PairingState {
                store,
                invite: None,
            }),
            copy_grants: Mutex::new(HashMap::new()),
            copy_checks: Semaphore::new(2),
            handoff: Semaphore::new(1),
            copy_streams: Arc::new(Semaphore::new(4)),
            _store_lock: lock,
        });
        let private = Router::new()
            .route("/v1/status", get(status))
            .route("/v1/downloads", post(add_download))
            .route("/v1/handoff", post(handoff))
            .route("/v1/handoff/status", post(handoff_status))
            .route("/v1/downloads/size", post(download_size))
            .route("/v1/downloads/{id}", get(get_download))
            .route("/v1/copies/find", post(find_copy))
            .route("/v1/copies/{id}", get(download_copy))
            .route_layer(middleware::from_fn_with_state(state.clone(), authenticate));
        let router = Router::new()
            .route("/v1/pair", post(pair))
            .merge(private)
            .layer(DefaultBodyLimit::max(MAX_BODY))
            .layer(middleware::from_fn(limit_request))
            .with_state(state.clone());

        let handle = axum_server::Handle::new();
        let mut server = axum_server::from_tcp(listener)?
            .acceptor(RustlsAcceptor::new(tls).handshake_timeout(TLS_TIMEOUT))
            .http1_only()
            .handle(handle.clone());
        server
            .http_builder()
            .http1()
            .timer(hyper_util::rt::TokioTimer::new())
            .header_read_timeout(Duration::from_secs(10));
        let copy_state = state.clone();
        let task = tokio::spawn(async move {
            let run_server =
                server.serve(router.into_make_service_with_connect_info::<SocketAddr>());
            tokio::pin!(run_server);
            let responder = respond_to_discovery(&copy_state, address);
            tokio::pin!(responder);
            let mut cleanup = tokio::time::interval(COPY_CLEANUP_INTERVAL);
            cleanup.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    result = &mut run_server => return result,
                    _ = &mut responder => unreachable!(),
                    _ = cleanup.tick() => {
                        if let Ok(mut pairing) = copy_state.pairing.lock() {
                            pairing.invite.take_if(|invite| invite.expires <= Instant::now());
                        }
                        if let Ok(mut grants) = copy_state.copy_grants.lock() {
                            let now = Instant::now();
                            grants.retain(|_, grant| grant.expires > now);
                        }
                    }
                }
            }
        });
        Ok(Self {
            state,
            address,
            server: handle,
            task,
        })
    }

    pub fn local_addr(&self) -> SocketAddrV4 {
        self.address
    }

    /// Wake the local queue after a paired peer submits a download. No URL or
    /// peer metadata crosses this boundary. Rapid submissions can coalesce.
    pub fn accepted_downloads(&self) -> tokio::sync::watch::Receiver<()> {
        self.state.accepted.subscribe()
    }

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
        self.create_invite(allow_copy, Some(Box::new(on_paired)), None, None)
            .map(|issued| issued.invite)
    }

    fn create_invite(
        &self,
        allow_copy: bool,
        on_paired: Option<OnPaired>,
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
        state.invite = Some(PendingInvite {
            peer_id: peer_id.clone(),
            expected_ip,
            on_paired,
            digest: token_digest(&token),
            expires: Instant::now() + INVITE_LIFETIME,
            allow_copy,
        });
        Ok(crate::IssuedInvite {
            peer_id,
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
        let before = store.peers.len();
        store.peers.retain(|peer| peer.peer.peer_id != peer_id);
        if store.peers.len() == before {
            return Ok(false);
        }
        save_store(&path, &store)?;
        Ok(true)
    }

    pub fn revoke(&self, peer_id: &str) -> Result<bool, LanError> {
        let mut state = self
            .state
            .pairing
            .lock()
            .map_err(|_| LanError::Unavailable)?;
        let mut updated = state.store.clone();
        updated.peers.retain(|peer| peer.peer.peer_id != peer_id);
        if updated.peers.len() == state.store.peers.len() {
            return Ok(false);
        }
        save_store(&self.state.state_path, &updated)?;
        state.store = updated;
        self.state
            .copy_grants
            .lock()
            .map_err(|_| LanError::Unavailable)?
            .remove(peer_id);
        Ok(true)
    }

    pub fn shutdown(&self) {
        self.server.shutdown();
    }

    pub async fn stop(mut self) -> Result<(), LanError> {
        self.shutdown();
        (&mut self.task)
            .await
            .map_err(|_| LanError::Unavailable)??;
        // An unfinished TLS handshake can briefly retain the router and credentials lock.
        tokio::time::timeout(TLS_TIMEOUT + Duration::from_secs(1), async {
            while self.server.connection_count() != 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .map_err(|_| LanError::Unavailable)?;
        Ok(())
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.shutdown();
    }
}

async fn respond_to_discovery(state: &HostState, bound: SocketAddrV4) {
    // UDP is independent of HTTPS. A busy port or transient interface error
    // must not make a paired host undiscoverable until the next app restart.
    let interface = if bound.ip().is_loopback() {
        *bound.ip()
    } else {
        Ipv4Addr::UNSPECIFIED
    };
    let initial = Duration::from_millis(250);
    let mut backoff = initial;
    let mut packet = crate::discovery::packet_buffer();
    loop {
        if let Ok(socket) = tokio::net::UdpSocket::bind((interface, bound.port())).await {
            backoff = initial;
            while let Ok((size, source)) = socket.recv_from(&mut packet).await {
                let SocketAddr::V4(source) = source else {
                    continue;
                };
                if !is_local_address(*source.ip())
                    || source.ip().is_loopback() != bound.ip().is_loopback()
                {
                    continue;
                }
                let reply = state.pairing.lock().ok().and_then(|pairing| {
                    crate::discovery::answer(
                        &packet[..size],
                        pairing.store.peers.iter().map(|p| &p.token_digest),
                    )
                });
                if let Some(reply) = reply {
                    let _ = socket.send_to(&reply, source).await;
                }
            }
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

async fn limit_request(request: Request, next: Next) -> Response {
    let timeout = if request.uri().path() == "/v1/handoff" {
        crate::HANDOFF_TIMEOUT
    } else {
        REQUEST_TIMEOUT
    };
    let mut response = match tokio::time::timeout(timeout, next.run(request)).await {
        Ok(response) => response,
        Err(_) => Failure(LanError::Unavailable).into_response(),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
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
struct Credential([u8; 32]);

impl Credential {
    fn verify(self, state: &HostState) -> io::Result<()> {
        if state.pairing.lock().is_ok_and(|pairing| {
            pairing
                .store
                .peers
                .iter()
                .any(|record| record.token_digest == self.0)
        }) {
            Ok(())
        } else {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
    }
}

async fn authenticate(
    State(state): State<Arc<HostState>>,
    mut request: Request,
    next: Next,
) -> Result<Response, Failure> {
    let digest = authorization(request.headers()).ok_or(LanError::Unauthorized)?;
    let peer = {
        let pairing = state.pairing.lock().map_err(|_| LanError::Unavailable)?;
        pairing
            .store
            .peers
            .iter()
            .find(|peer| peer.token_digest == digest)
            .map(|record| record.peer.clone())
            .ok_or(LanError::Unauthorized)?
    };
    request.extensions_mut().insert(peer);
    request.extensions_mut().insert(Credential(digest));
    Ok(next.run(request).await)
}

async fn pair(
    State(state): State<Arc<HostState>>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    request: Result<Json<PairRequest>, JsonRejection>,
) -> Result<Json<PairResponse>, Failure> {
    let request = json_body(request)?;
    let (mut response, on_paired) = accept_pair(&state, &request, source, authorization(&headers))?;
    if let Some(on_paired) = on_paired {
        // Only call back the device that presented the code. A failed return
        // path must leave the original direction usable.
        let mut back = None;
        if let Some(invite) = request
            .return_invite
            .filter(|i| source.ip() == *i.address.ip())
        {
            let connect = crate::pair(invite, state.device_name.clone());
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
) -> Result<(PairResponse, Option<OnPaired>), LanError> {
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
        .find(|record| invite.expected_ip.is_none() && Some(record.token_digest) == previous)
        .map(|record| record.peer.peer_id.clone())
        .unwrap_or_else(|| invite.peer_id.clone());
    let token = new_token()?;
    let mut updated = pairing.store.clone();
    updated
        .peers
        .retain(|record| record.peer.peer_id != peer_id);
    if updated.peers.len() >= MAX_PEERS {
        return Err(LanError::Conflict.into());
    }
    updated.peers.push(StoredPeer {
        peer: PairedPeer {
            peer_id: peer_id.clone(),
            device_name: device_name.clone(),
            allow_copy: invite.allow_copy,
        },
        token_digest: token_digest(&token),
    });
    save_store(&state.state_path, &updated)?;
    pairing.store = updated;
    state
        .copy_grants
        .lock()
        .map_err(|_| LanError::Unavailable)?
        .remove(&peer_id);
    let on_paired = pairing.invite.take().and_then(|invite| invite.on_paired);
    Ok((
        PairResponse {
            paired_back: false,
            peer_id,
            token,
            device_name: state.device_name.clone(),
        },
        on_paired,
    ))
}

async fn status(State(state): State<Arc<HostState>>) -> Result<Json<SpaceStatus>, Failure> {
    let free_bytes = fs2::available_space(&state.destination)?;
    let available_bytes = state
        .engine
        .available_remote_space(&state.destination, state.reserve_bytes)?;
    Ok(Json(SpaceStatus {
        device_name: state.device_name.clone(),
        free_bytes,
        available_bytes: available_bytes.min(free_bytes),
        reserve_bytes: state.reserve_bytes,
    }))
}

async fn add_download(
    State(state): State<Arc<HostState>>,
    Extension(peer): Extension<PairedPeer>,
    request: Result<Json<RemoteRequest>, JsonRejection>,
) -> Result<Json<RemoteDownload>, Failure> {
    let request = json_body(request)?;
    let directory = state
        .destination
        .to_str()
        .ok_or_else(|| LanError::InvalidInput("The host folder path is unavailable.".into()))?;
    let download = state
        .engine
        .add_remote(
            AddRequest {
                url: request.url,
                directory: directory.to_owned(),
                file_name: request.file_name,
                connections: None,
            },
            request.size_bytes,
            state.reserve_bytes,
            &peer.peer_id,
            &request.request_id,
        )
        .await?;
    let _ = state.accepted.send(());
    Ok(Json(download.into()))
}

async fn handoff_status(
    State(state): State<Arc<HostState>>,
    Extension(credential): Extension<Credential>,
    Extension(peer): Extension<PairedPeer>,
    body: Body,
) -> Result<Json<Option<RemoteDownload>>, Failure> {
    let metadata = axum::body::to_bytes(body, bododownload_engine::handoff::MAX_METADATA)
        .await
        .map_err(|_| LanError::Protocol)?;
    credential
        .verify(&state)
        .map_err(|_| LanError::Unauthorized)?;
    let receipt = state.engine.handoff_status(&metadata, &peer.peer_id)?;
    if receipt.is_none() {
        if let Some(wait) = state.engine.waiting_reason() {
            return Err(LanError::InvalidInput(wait.to_owned()).into());
        }
    }
    Ok(Json(receipt.map(Into::into)))
}

async fn handoff(
    State(state): State<Arc<HostState>>,
    Extension(credential): Extension<Credential>,
    Extension(peer): Extension<PairedPeer>,
    body: Body,
) -> Result<Json<RemoteDownload>, Failure> {
    let _permit = state
        .handoff
        .try_acquire()
        .map_err(|_| LanError::Unavailable)?;
    if let Some(wait) = state.engine.waiting_reason() {
        return Err(LanError::InvalidInput(wait.to_owned()).into());
    }
    let stream = body.into_data_stream().map(|chunk| {
        credential.verify(&state)?;
        chunk.map_err(io::Error::other)
    });
    let download = state
        .engine
        .receive_handoff(
            tokio_util::io::StreamReader::new(stream),
            &state.destination,
            state.reserve_bytes,
            &peer.peer_id,
        )
        .await?;
    let _ = state.accepted.send(());
    Ok(Json(download.into()))
}

async fn download_size(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    request: Result<Json<SizeRequest>, JsonRejection>,
) -> Result<Json<RemoteProbe>, Failure> {
    let request = json_body(request)?;
    if let Some(wait) = state.engine.waiting_reason() {
        return Err(LanError::InvalidInput(wait.to_owned()).into());
    }
    if headers
        .get(SUGGEST_FILENAME)
        .is_some_and(|value| value == "1")
    {
        let probe = state.engine.probe_link(&request.url).await?;
        return Ok(Json(RemoteProbe {
            size_bytes: probe.total_bytes,
            file_name: Some(probe.file_name),
        }));
    }
    Ok(Json(RemoteProbe {
        size_bytes: state.engine.probe_size(&request.url).await?,
        file_name: None,
    }))
}

async fn get_download(
    State(state): State<Arc<HostState>>,
    Extension(peer): Extension<PairedPeer>,
    RoutePath(id): RoutePath<String>,
) -> Result<Json<RemoteDownload>, Failure> {
    Ok(Json(
        state.engine.remote_download(&id, &peer.peer_id)?.into(),
    ))
}

async fn find_copy(
    State(state): State<Arc<HostState>>,
    Extension(credential): Extension<Credential>,
    Extension(peer): Extension<PairedPeer>,
    request: Result<Json<CopyQuery>, JsonRejection>,
) -> Result<Json<Option<KnownCopy>>, Failure> {
    if !peer.allow_copy {
        return Err(LanError::Forbidden.into());
    }
    let request = json_body(request)?;
    let _permit = state
        .copy_checks
        .try_acquire()
        .map_err(|_| LanError::Unavailable)?;
    let copy = copies::find(&state.engine, request).await?;
    let pairing = state.pairing.lock().map_err(|_| LanError::Unavailable)?;
    if !pairing
        .store
        .peers
        .iter()
        .any(|record| record.token_digest == credential.0 && record.peer.allow_copy)
    {
        return Err(LanError::Unauthorized.into());
    }
    let mut grants = state
        .copy_grants
        .lock()
        .map_err(|_| LanError::Unavailable)?;
    let now = Instant::now();
    grants.retain(|_, grant| grant.expires > now);
    let Some(copy) = copy else {
        grants.remove(&peer.peer_id);
        return Ok(Json(None));
    };
    let mut info = copy.info.clone();
    let id = uuid::Uuid::new_v4().to_string();
    info.id.clone_from(&id);
    grants.insert(
        peer.peer_id,
        CopyGrant {
            id,
            expires: now + COPY_LIFETIME,
            copy,
        },
    );
    Ok(Json(Some(info)))
}

async fn download_copy(
    State(state): State<Arc<HostState>>,
    Extension(credential): Extension<Credential>,
    Extension(peer): Extension<PairedPeer>,
    RoutePath(id): RoutePath<String>,
) -> Result<Response, Failure> {
    if !peer.allow_copy {
        return Err(LanError::Forbidden.into());
    }
    let permit = state
        .copy_streams
        .clone()
        .try_acquire_owned()
        .map_err(|_| LanError::Unavailable)?;
    let copy = {
        let mut grants = state
            .copy_grants
            .lock()
            .map_err(|_| LanError::Unavailable)?;
        let now = Instant::now();
        grants.retain(|_, grant| grant.expires > now);
        if !grants
            .get(&peer.peer_id)
            .is_some_and(|grant| grant.id == id)
        {
            return Err(LanError::NotFound.into());
        }
        grants.remove(&peer.peer_id).ok_or(LanError::NotFound)?.copy
    };
    let length = copy.info.size_bytes;
    let file = copy.take_file().await?;
    let stream = ReaderStream::with_capacity(file.take(length), copies::COPY_BUFFER_BYTES).map(
        move |chunk| {
            let _permit = &permit;
            credential.verify(&state)?;
            chunk
        },
    );
    let mut response = Body::from_stream(stream).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    Ok(response)
}

fn json_body<T>(request: Result<Json<T>, JsonRejection>) -> Result<T, LanError> {
    request
        .map(|Json(body)| body)
        .map_err(|_| LanError::InvalidInput("The request body is invalid.".into()))
}

fn device_name(value: &str) -> Result<String, LanError> {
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

impl TlsIdentity {
    fn generate(ip: Ipv4Addr) -> Result<Self, LanError> {
        let certificate = rcgen::generate_simple_self_signed(vec![ip.to_string()])
            .map_err(|_| LanError::Protocol)?;
        Ok(Self {
            ip,
            certificate: STANDARD.encode(certificate.cert.der()),
            private_key: STANDARD.encode(certificate.signing_key.serialize_der()),
        })
    }

    fn rustls_config(&self) -> Result<RustlsConfig, LanError> {
        let cert = STANDARD
            .decode(&self.certificate)
            .map_err(|_| LanError::Protocol)?;
        let key = STANDARD
            .decode(&self.private_key)
            .map_err(|_| LanError::Protocol)?;
        let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|_| LanError::Protocol)?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert)],
            PrivatePkcs8KeyDer::from(key).into(),
        )
        .map_err(|_| LanError::Protocol)?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(RustlsConfig::from_config(Arc::new(config)))
    }
}

fn open_store(directory: &Path, ip: Ipv4Addr) -> Result<(PathBuf, Store, File), LanError> {
    let (path, store, lock) = read_store(directory)?;
    let store = match store {
        Some(existing) => return Ok((path, existing, lock)),
        None => Store {
            identity: TlsIdentity::generate(ip)?,
            peers: Vec::new(),
        },
    };
    save_store(&path, &store)?;
    Ok((path, store, lock))
}

fn read_store(directory: &Path) -> Result<(PathBuf, Option<Store>, File), LanError> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(directory)?;
    let metadata = directory.symlink_metadata()?;
    if !metadata.file_type().is_dir() || !private_permissions(&metadata) {
        return Err(LanError::InvalidInput(
            "The LAN settings folder must be private.".into(),
        ));
    }
    let state_path = directory.join("host.json");
    let lock_path = directory.join("host.lock");
    let mut lock_options = OpenOptions::new();
    lock_options
        .read(true)
        .write(true)
        .create(true)
        .truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        lock_options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = lock_options.open(lock_path)?;
    FileExt::try_lock_exclusive(&lock).map_err(|_| LanError::Conflict)?;
    let store = match state_path.symlink_metadata() {
        Ok(metadata)
            if metadata.file_type().is_file()
                && private_permissions(&metadata)
                && metadata.len() <= MAX_STATE =>
        {
            let mut bytes = Vec::new();
            File::open(&state_path)?
                .take(MAX_STATE + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_STATE {
                return Err(LanError::Protocol);
            }
            let store: Store = serde_json::from_slice(&bytes)?;
            if store.peers.len() > MAX_PEERS {
                return Err(LanError::Protocol);
            }
            Some(store)
        }
        Ok(_) => return Err(LanError::Protocol),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    Ok((state_path, store, lock))
}

fn save_store(path: &Path, store: &Store) -> Result<(), LanError> {
    let directory = path.parent().ok_or(LanError::Protocol)?;
    let mut temp = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(temp.as_file_mut(), store)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn private_permissions(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o077 == 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

struct Failure(LanError);

impl<E: Into<LanError>> From<E> for Failure {
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let error = self.0.api_error();
        let status = match error.code.as_str() {
            "invalid_request" => StatusCode::BAD_REQUEST,
            "unauthorized" => StatusCode::UNAUTHORIZED,
            "forbidden" => StatusCode::FORBIDDEN,
            "not_found" => StatusCode::NOT_FOUND,
            "conflict" => StatusCode::CONFLICT,
            "copy_mismatch" => StatusCode::CONFLICT,
            "insufficient_space" => StatusCode::INSUFFICIENT_STORAGE,
            "unavailable" => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let mut response = (status, Json(error)).into_response();
        if status == StatusCode::UNAUTHORIZED {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{pair as pair_device, Client};

    #[tokio::test]
    async fn discovery_recovers_when_the_udp_port_was_busy_at_startup() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().join("queue")).unwrap();
        let reserved = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = reserved.local_addr().unwrap().port();
        let host = Host::start(
            engine,
            HostConfig {
                bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
                destination: dir.path().to_owned(),
                state_directory: dir.path().join("lan"),
                reserve_bytes: 0,
                device_name: "Test host".into(),
            },
        )
        .await
        .unwrap();
        let paired = pair_device(host.invite(false).unwrap(), "Phone".into())
            .await
            .unwrap();
        drop(reserved);
        let (_, _, status) = paired
            .rediscover()
            .await
            .expect("a temporary UDP bind failure must not disable discovery for the session");
        assert_eq!(status.device_name, "Test host");
        host.stop().await.unwrap();
    }

    #[tokio::test]
    async fn previous_ip_remains_pinned_on_discovery_and_new_invites() {
        let directory = tempfile::tempdir().unwrap();
        let engine = Engine::open(directory.path().join("queue")).unwrap();
        let state_directory = directory.path().join("lan");
        // Simulate DHCP without requiring a second OS network interface.
        let old_ip = Ipv4Addr::new(127, 0, 0, 2);
        let old_identity = open_store(&state_directory, old_ip).unwrap().1.identity;
        let host = Host::start(
            engine,
            HostConfig {
                bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
                destination: directory.path().to_owned(),
                state_directory,
                reserve_bytes: 0,
                device_name: "Test host".into(),
            },
        )
        .await
        .unwrap();
        let invite = host.invite(false).unwrap();
        assert_eq!(invite.certificate, old_identity.certificate);
        assert_eq!(invite.certificate_ip, Some(old_ip));
        let mut old = pair_device(invite, "Paired phone".into()).await.unwrap();
        old.address.set_ip(old_ip);
        old.certificate_ip = None;
        let (found, _, status) = old.rediscover().await.unwrap();
        assert_eq!(status.device_name, "Test host");
        assert_eq!(found.address, host.local_addr());
        assert_eq!(found.peer_id, old.peer_id);
        assert_eq!(found.token, old.token);
        assert_eq!(found.certificate, old.certificate);
        assert_eq!(found.certificate_ip, Some(old_ip));
        let saved: PairedDevice =
            serde_json::from_slice(&serde_json::to_vec(&found).unwrap()).unwrap();
        Client::new(&saved).unwrap().status().await.unwrap();
        // A matching datagram cannot authorize a substituted certificate.
        old.certificate = TlsIdentity::generate(old_ip).unwrap().certificate;
        assert!(old.rediscover().await.is_err());
        let mut stale = saved.clone();
        stale.address.set_ip(old_ip);
        stale.certificate_ip = None;
        // Pasting a code without the optional original-IP suffix must not
        // discard the certificate name already authenticated by this pairing.
        let mut renewal = host.invite(false).unwrap();
        renewal.certificate_ip = None;
        let renewed = crate::pair_with_return(renewal, "Phone".into(), None, Some(&stale))
            .await
            .unwrap();
        assert_eq!(renewed.peer_id, saved.peer_id);
        Client::new(&renewed)
            .unwrap()
            .status()
            .await
            .expect("new credentials must still use the verified certificate name");
        assert_eq!(host.peers().unwrap().len(), 1);
        assert!(host.revoke(&renewed.peer_id).unwrap());
        assert!(renewed.rediscover().await.is_err());
        host.stop().await.unwrap();
    }

    #[tokio::test]
    async fn pairing_is_single_use_and_credentials_survive_a_restart_until_revoked() {
        let directory = tempfile::tempdir().unwrap();
        let engine = Engine::open(directory.path().join("queue")).unwrap();
        let config = || HostConfig {
            bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            destination: directory.path().to_owned(),
            state_directory: directory.path().join("lan"),
            reserve_bytes: 0,
            device_name: "Test host".into(),
        };
        let host = Host::start(engine.clone(), config()).await.unwrap();
        let invite = host.invite(false).unwrap();
        let mut first = pair_device(invite.clone(), "First device".into())
            .await
            .unwrap();
        assert_ne!(first.token, invite.token);
        assert_eq!(first.device_name, "Test host");
        assert!(matches!(
            pair_device(invite.clone(), "Reused invite".into()).await,
            Err(LanError::Remote(error)) if error.code == "unauthorized"
        ));
        let mut second = pair_device(host.invite(true).unwrap(), "Other device".into())
            .await
            .unwrap();
        assert_ne!(second.token, first.token);
        let peers = host.peers().unwrap();
        assert_eq!(peers[0].device_name, "First device");
        assert!(!peers[0].allow_copy);
        assert!(peers[1].allow_copy);
        let persisted = fs::read_to_string(config().state_directory.join("host.json")).unwrap();
        assert!(!persisted.contains(&first.token));
        assert!(!persisted.contains(&second.token));
        assert!(!persisted.contains(&invite.token));

        host.stop().await.unwrap();
        let restarted = Host::start(engine, config()).await.unwrap();
        assert_eq!(
            restarted.invite(false).unwrap().certificate,
            invite.certificate
        );
        first.address = restarted.local_addr();
        second.address = restarted.local_addr();
        let first_client = Client::new(&first).unwrap();
        assert_eq!(
            first_client.status().await.unwrap().device_name,
            "Test host"
        );
        assert!(restarted.revoke(&first.peer_id).unwrap());
        assert!(matches!(
            first_client.status().await,
            Err(LanError::Remote(error)) if error.code == "unauthorized"
        ));
        assert!(Client::new(&second).unwrap().status().await.is_ok());
        assert!(!restarted.revoke(&first.peer_id).unwrap());
        restarted.stop().await.unwrap();
    }
}

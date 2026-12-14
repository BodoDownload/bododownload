use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Path as RoutePath, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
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
    is_local_address, CopyQuery, KnownCopy, LanError, PairRequest, PairResponse, PairedPeer,
    PairingInvite, RemoteDownload, RemoteRequest, SizeRequest, SizeResponse, SpaceStatus,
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

struct PendingInvite {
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
            copy_streams: Arc::new(Semaphore::new(4)),
            _store_lock: lock,
        });
        let private = Router::new()
            .route("/v1/status", get(status))
            .route("/v1/downloads", post(add_download))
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
            let run_server = server.serve(router.into_make_service());
            tokio::pin!(run_server);
            let mut cleanup = tokio::time::interval(COPY_CLEANUP_INTERVAL);
            cleanup.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    result = &mut run_server => return result,
                    _ = cleanup.tick() => {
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
        if self.task.is_finished() {
            return Err(LanError::Unavailable);
        }
        let token = new_token()?;
        let mut state = self
            .state
            .pairing
            .lock()
            .map_err(|_| LanError::Unavailable)?;
        state.invite = Some(PendingInvite {
            digest: token_digest(&token),
            expires: Instant::now() + INVITE_LIFETIME,
            allow_copy,
        });
        Ok(PairingInvite {
            address: self.address,
            certificate: state.store.identity.certificate.clone(),
            token,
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

async fn limit_request(request: Request, next: Next) -> Response {
    let mut response = match tokio::time::timeout(REQUEST_TIMEOUT, next.run(request)).await {
        Ok(response) => response,
        Err(_) => Failure(LanError::Unavailable).into_response(),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn authenticate(
    State(state): State<Arc<HostState>>,
    mut request: Request,
    next: Next,
) -> Result<Response, Failure> {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|token| token.len() == TOKEN_LENGTH)
        .ok_or(LanError::Unauthorized)?;
    let digest = token_digest(token);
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
    Ok(next.run(request).await)
}

async fn pair(
    State(state): State<Arc<HostState>>,
    request: Result<Json<PairRequest>, JsonRejection>,
) -> Result<Json<PairResponse>, Failure> {
    let request = json_body(request)?;
    let device_name = device_name(&request.device_name)?;
    if request.token.len() != TOKEN_LENGTH {
        return Err(LanError::Unauthorized.into());
    }
    let mut pairing = state.pairing.lock().map_err(|_| LanError::Unavailable)?;
    let invite = pairing
        .invite
        .as_ref()
        .filter(|invite| {
            invite.expires > Instant::now() && invite.digest == token_digest(&request.token)
        })
        .ok_or(LanError::Unauthorized)?;
    if pairing.store.peers.len() >= MAX_PEERS {
        return Err(LanError::Conflict.into());
    }
    let peer_id = uuid::Uuid::new_v4().to_string();
    let token = new_token()?;
    let mut updated = pairing.store.clone();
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
    pairing.invite = None;
    Ok(Json(PairResponse {
        peer_id,
        token,
        device_name: state.device_name.clone(),
    }))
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

async fn download_size(
    State(state): State<Arc<HostState>>,
    request: Result<Json<SizeRequest>, JsonRejection>,
) -> Result<Json<SizeResponse>, Failure> {
    let request = json_body(request)?;
    let size_bytes = state.engine.probe_size(&request.url).await?;
    Ok(Json(SizeResponse { size_bytes }))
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
        .any(|record| record.peer.peer_id == peer.peer_id)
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
            let mut store: Store = serde_json::from_slice(&bytes)?;
            if store.peers.len() > MAX_PEERS {
                return Err(LanError::Protocol);
            }
            if store.identity.ip != ip {
                store.identity = TlsIdentity::generate(ip)?;
                save_store(&state_path, &store)?;
            }
            store
        }
        Ok(_) => return Err(LanError::Protocol),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let store = Store {
                identity: TlsIdentity::generate(ip)?,
                peers: Vec::new(),
            };
            save_store(&state_path, &store)?;
            store
        }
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

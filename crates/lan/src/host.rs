//! Listener lifecycle and routing. HTTP handlers share state for the lifetime of one host.
mod http;
mod pairing;
mod sharing;
mod store;
#[cfg(test)]
mod tests;
mod transfers;

use std::fs::File;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::DefaultBodyLimit;
use axum::middleware;
use axum::routing::{get, post};
use axum::Router;
use axum_server::tls_rustls::RustlsAcceptor;
use bododownload_engine::Engine;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

use self::pairing::PairingState;
use self::sharing::CopyGrants;
use crate::{is_local_address, routes, LanError};

const CLEANUP_INTERVAL: Duration = Duration::from_secs(5);
const TLS_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_BODY: usize = 32 * 1024;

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
    copies: CopyGrants,
    handoff: Semaphore,
    _store_lock: File,
}

impl Host {
    pub async fn start(engine: Engine, config: HostConfig) -> Result<Self, LanError> {
        if !is_local_address(*config.bind.ip()) {
            return Err(LanError::InvalidInput(
                "Choose a local IPv4 address.".into(),
            ));
        }
        let device_name = pairing::device_name(&config.device_name)?;
        let destination = config.destination.canonicalize()?;
        engine.available_remote_space(&destination, config.reserve_bytes)?;

        let listener = TcpListener::bind(config.bind)?;
        listener.set_nonblocking(true)?;
        let SocketAddr::V4(address) = listener.local_addr()? else {
            return Err(LanError::Protocol);
        };
        let (state_path, store, lock) = store::open_store(&config.state_directory, *address.ip())?;
        let tls = store.identity.rustls_config()?;
        let state = Arc::new(HostState {
            engine,
            accepted: tokio::sync::watch::Sender::new(()),
            destination,
            state_path,
            device_name,
            reserve_bytes: config.reserve_bytes,
            pairing: Mutex::new(PairingState::new(store)),
            copies: CopyGrants::new(),
            handoff: Semaphore::new(1),
            _store_lock: lock,
        });
        let router = router(state.clone());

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
        let service = state.clone();
        let task = tokio::spawn(async move {
            let run_server =
                server.serve(router.into_make_service_with_connect_info::<SocketAddr>());
            tokio::pin!(run_server);
            let responder = respond_to_discovery(&service, address);
            tokio::pin!(responder);
            let mut cleanup = tokio::time::interval(CLEANUP_INTERVAL);
            cleanup.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    result = &mut run_server => return result,
                    _ = &mut responder => unreachable!(),
                    _ = cleanup.tick() => {
                        if let Ok(mut pairing) = service.pairing.lock() {
                            pairing.expire(Instant::now());
                        }
                        service.copies.expire(Instant::now());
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

    /// iOS closes the socket of a suspended app while the server keeps waiting
    /// on it. Only a refused connection proves that, so a timeout is not enough.
    pub async fn is_listening(&self) -> bool {
        if self.task.is_finished() {
            return false;
        }
        let connect = tokio::net::TcpStream::connect(self.address);
        !matches!(
            tokio::time::timeout(Duration::from_secs(5), connect).await,
            Ok(Err(error)) if error.kind() == io::ErrorKind::ConnectionRefused
        )
    }

    /// Wake the local queue after a paired peer submits a download. No URL or
    /// peer metadata crosses this boundary. Rapid submissions can coalesce.
    pub fn accepted_downloads(&self) -> tokio::sync::watch::Receiver<()> {
        self.state.accepted.subscribe()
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

fn router(state: Arc<HostState>) -> Router {
    let private = Router::new()
        .route(routes::STATUS, get(transfers::status))
        .route(routes::DOWNLOADS, post(transfers::add_download))
        .route(routes::HANDOFF, post(transfers::handoff))
        .route(routes::HANDOFF_STATUS, post(transfers::handoff_status))
        .route(routes::SIZE, post(transfers::download_size))
        .route(&routes::download("{id}"), get(transfers::get_download))
        .route(routes::FIND_COPY, post(sharing::find_copy))
        .route(&routes::copy("{id}"), get(sharing::download_copy))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            pairing::authenticate,
        ));
    Router::new()
        .route(routes::PAIR, post(pairing::pair))
        .merge(private)
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn(http::limit_request))
        .with_state(state)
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
                    crate::discovery::answer(&packet[..size], pairing.peer_digests())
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

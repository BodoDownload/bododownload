//! Lookup and stream single-use grants for completed files.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{rejection::JsonRejection, Path as RoutePath, State};
use axum::http::{header, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use futures_util::StreamExt;
use tokio::io::AsyncReadExt;
use tokio::sync::Semaphore;
use tokio_util::io::ReaderStream;

use super::http::{json_body, Failure};
use super::pairing::Credential;
use super::HostState;
use crate::copies::{self, CopyMatch};
use crate::{CopyQuery, KnownCopy, LanError, PairedPeer};

const COPY_LIFETIME: Duration = Duration::from_secs(90);

struct CopyGrant {
    id: String,
    expires: Instant,
    copy: CopyMatch,
}

pub(super) struct CopyGrants {
    pending: Mutex<HashMap<String, CopyGrant>>,
    checks: Semaphore,
    streams: Arc<Semaphore>,
}

impl CopyGrants {
    pub(super) fn new() -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
            checks: Semaphore::new(2),
            streams: Arc::new(Semaphore::new(4)),
        }
    }

    pub(super) fn remove(&self, peer_id: &str) -> Result<(), LanError> {
        self.pending
            .lock()
            .map_err(|_| LanError::Unavailable)?
            .remove(peer_id);
        Ok(())
    }

    pub(super) fn expire(&self, now: Instant) {
        if let Ok(mut grants) = self.pending.lock() {
            grants.retain(|_, grant| grant.expires > now);
        }
    }
}

pub(super) async fn find_copy(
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
        .copies
        .checks
        .try_acquire()
        .map_err(|_| LanError::Unavailable)?;
    let copy = copies::find(&state.engine, request).await?;
    let pairing = state.pairing.lock().map_err(|_| LanError::Unavailable)?;
    // Hold the pairing lock until insertion. Revocation uses the same
    // pairing-then-grants order, so a stale lookup cannot recreate a grant.
    if !pairing.permits_copy(credential) {
        return Err(LanError::Unauthorized.into());
    }
    let mut grants = state
        .copies
        .pending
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

pub(super) async fn download_copy(
    State(state): State<Arc<HostState>>,
    Extension(credential): Extension<Credential>,
    Extension(peer): Extension<PairedPeer>,
    RoutePath(id): RoutePath<String>,
) -> Result<Response, Failure> {
    if !peer.allow_copy {
        return Err(LanError::Forbidden.into());
    }
    let permit = state
        .copies
        .streams
        .clone()
        .try_acquire_owned()
        .map_err(|_| LanError::Unavailable)?;
    let copy = {
        let mut grants = state
            .copies
            .pending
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

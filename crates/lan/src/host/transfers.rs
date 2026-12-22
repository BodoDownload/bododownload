//! Adapt an authenticated device's requests to the download engine.
use std::io;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{rejection::JsonRejection, Path as RoutePath, State};
use axum::http::HeaderMap;
use axum::{Extension, Json};
use bododownload_engine::AddRequest;
use futures_util::StreamExt;

use super::http::{json_body, Failure};
use super::pairing::Credential;
use super::HostState;
use crate::{
    LanError, PairedPeer, RemoteDownload, RemoteProbe, RemoteRequest, SizeRequest, SpaceStatus,
    HANDOFF_FILE, SUGGEST_FILENAME,
};

pub(super) async fn status(
    State(state): State<Arc<HostState>>,
) -> Result<Json<SpaceStatus>, Failure> {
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

pub(super) async fn add_download(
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

fn handoff_file(headers: &HeaderMap) -> Option<&str> {
    headers.get(HANDOFF_FILE)?.to_str().ok()
}

pub(super) async fn handoff_status(
    State(state): State<Arc<HostState>>,
    Extension(credential): Extension<Credential>,
    Extension(peer): Extension<PairedPeer>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<Option<RemoteDownload>>, Failure> {
    let metadata = axum::body::to_bytes(body, bododownload_engine::handoff::MAX_METADATA)
        .await
        .map_err(|_| LanError::Protocol)?;
    credential
        .verify(&state)
        .map_err(|_| LanError::Unauthorized)?;
    let receipt = state
        .engine
        .handoff_status(&metadata, handoff_file(&headers), &peer.peer_id)?;
    if receipt.is_none() {
        if let Some(wait) = state.engine.waiting_reason() {
            return Err(LanError::InvalidInput(wait.to_owned()).into());
        }
    }
    Ok(Json(receipt.map(Into::into)))
}

pub(super) async fn handoff(
    State(state): State<Arc<HostState>>,
    Extension(credential): Extension<Credential>,
    Extension(peer): Extension<PairedPeer>,
    headers: HeaderMap,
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
            handoff_file(&headers),
            &state.destination,
            state.reserve_bytes,
            &peer.peer_id,
        )
        .await?;
    let _ = state.accepted.send(());
    Ok(Json(download.into()))
}

pub(super) async fn download_size(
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

pub(super) async fn get_download(
    State(state): State<Arc<HostState>>,
    Extension(peer): Extension<PairedPeer>,
    RoutePath(id): RoutePath<String>,
) -> Result<Json<RemoteDownload>, Failure> {
    Ok(Json(
        state.engine.remote_download(&id, &peer.peer_id)?.into(),
    ))
}

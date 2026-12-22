//! Paired-device downloads. This crate owns the v1 request and response
//! shapes. Client and host share the routes, while the engine owns queue
//! admission, transfer state and the files themselves.
//!
//! Client-only builds omit the listener, its persistent peer store and
//! outgoing range handoff. Keep common wire types independent of Axum.
mod client;
mod copies;
mod discovery;
mod routes;
#[cfg(feature = "host")]
const HANDOFF_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(24 * 3600);
#[cfg(feature = "host")]
mod host;

pub use client::{pair, pair_with_return, Client};
pub use copies::{find_local_copy, save_peer_copy, SavedCopy};
#[cfg(feature = "host")]
pub use host::{Host, HostConfig};

use bododownload_engine::{Download, DownloadState};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::{Arc, LazyLock, OnceLock};

// Other HTTP clients can enable a different rustls backend. Bind both ends
// of pairing to one provider without changing the process-wide default.
fn tls_provider() -> Arc<rustls::crypto::CryptoProvider> {
    static PROVIDER: LazyLock<Arc<rustls::crypto::CryptoProvider>> =
        LazyLock::new(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
    Arc::clone(&PROVIDER)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingInvite {
    pub address: SocketAddrV4,
    /// The original certificate SAN stays pinned even when DHCP moves the listener.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate_ip: Option<Ipv4Addr>,
    pub certificate: String,
    pub token: String,
}

/// Keep the locally assigned peer ID out of the wire format. Our own receiver
/// fills it in when the other device uses the invite, because that device may
/// keep an ID it already had.
pub struct IssuedInvite {
    pub invite: PairingInvite,
    pub(crate) accepted: Arc<OnceLock<String>>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedDevice {
    /// The other direction of this pairing, assigned by our own receiver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_peer_id: Option<String>,
    pub address: SocketAddrV4,
    /// The original certificate SAN stays pinned even when DHCP moves the listener.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate_ip: Option<Ipv4Addr>,
    pub certificate: String,
    pub peer_id: String,
    pub token: String,
    pub device_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedPeer {
    pub peer_id: String,
    pub device_name: String,
    pub allow_copy: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PairRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_invite: Option<PairingInvite>,
    pub token: String,
    pub device_name: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PairResponse {
    #[serde(default)]
    pub paired_back: bool,
    pub peer_id: String,
    pub token: String,
    pub device_name: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SizeRequest {
    pub url: String,
}

// A header leaves the strict v1 request body unchanged for older receivers.
const SUGGEST_FILENAME: &str = "x-bodo-suggest-filename";
/// Identifies a sent file whose address is signed again for every request. Hosts that don't
/// know this header ignore it.
#[cfg(feature = "host")]
const HANDOFF_FILE: &str = "x-bodo-handoff-file";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProbe {
    pub size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceStatus {
    pub device_name: String,
    pub free_bytes: u64,
    pub available_bytes: u64,
    pub reserve_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteRequest {
    pub request_id: String,
    pub url: String,
    pub file_name: Option<String>,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDownload {
    pub id: String,
    pub file_name: String,
    pub state: DownloadState,
    pub bytes_written: u64,
    pub total_bytes: Option<u64>,
    pub speed_bps: u64,
    pub connections: usize,
    pub error: Option<String>,
}

impl From<Download> for RemoteDownload {
    fn from(download: Download) -> Self {
        Self {
            id: download.id,
            file_name: download.file_name,
            state: download.state,
            bytes_written: download.bytes_written,
            total_bytes: download.total_bytes,
            speed_bps: download.speed_bps,
            connections: download.connections,
            error: download.error,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CopyQuery {
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownCopy {
    pub id: String,
    pub file_name: String,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiError {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_bytes: Option<u64>,
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LanError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("Pair this device again to connect.")]
    Unauthorized,
    #[error("This paired device cannot access that feature.")]
    Forbidden,
    #[error("The download or copy was not found.")]
    NotFound,
    #[error("This request conflicts with an earlier request.")]
    Conflict,
    #[error("The paired device is unavailable.")]
    Unavailable,
    #[error("The device returned an invalid response.")]
    Protocol,
    #[error("The file differs from the verified copy.")]
    CopyMismatch,
    #[error("{0}")]
    Remote(ApiError),
    #[error("File error: {0}")]
    Io(#[from] io::Error),
    #[error("Could not connect to the paired device.")]
    Network(#[from] reqwest::Error),
    #[error("The device data could not be read.")]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Engine(#[from] bododownload_engine::Error),
}

impl LanError {
    pub fn api_error(&self) -> ApiError {
        use bododownload_engine::Error as EngineError;
        if let Self::Remote(error) = self {
            return error.clone();
        }
        let mut required_bytes = None;
        let mut available_bytes = None;
        let code = match self {
            Self::InvalidInput(_)
            | Self::Engine(
                EngineError::InvalidUrl
                | EngineError::InvalidFileName
                | EngineError::InvalidExpectedLength
                | EngineError::InvalidRemoteIdentity,
            ) => "invalid_request",
            Self::Unauthorized => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::NotFound | Self::Engine(EngineError::NotFound) => "not_found",
            Self::Conflict
            | Self::Engine(EngineError::NameCollision | EngineError::RemoteRequestConflict) => {
                "conflict"
            }
            Self::Engine(EngineError::InsufficientSpace {
                required,
                available,
            }) => {
                required_bytes = Some(*required);
                available_bytes = Some(*available);
                "insufficient_space"
            }
            Self::CopyMismatch => "copy_mismatch",
            Self::Engine(EngineError::ReplacementMismatch | EngineError::InvalidStage) => {
                "source_unavailable"
            }
            Self::Engine(
                EngineError::HttpStatus(_)
                | EngineError::RetryStatus(..)
                | EngineError::Network
                | EngineError::Timeout
                | EngineError::UnsupportedEncoding
                | EngineError::InvalidRange,
            ) => "source_unavailable",
            _ => "unavailable",
        };
        let message = if code == "unavailable" {
            Self::Unavailable.to_string()
        } else {
            self.to_string()
        };
        ApiError {
            code: code.into(),
            message,
            required_bytes,
            available_bytes,
        }
    }
}

fn is_local_address(address: Ipv4Addr) -> bool {
    address.is_private() || address.is_loopback() || address.is_link_local()
}

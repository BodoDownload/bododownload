mod devices;

use bododownload_engine::Engine;
use bododownload_lan::{
    ApiError, Client, CopyQuery, KnownCopy, LanError, PairedDevice, PairingInvite, RemoteDownload,
    RemoteRequest, SavedCopy, SpaceStatus,
};
use devices::DeviceRegistry;
use serde::Serialize;
use std::net::SocketAddrV4;
use std::path::PathBuf;
use tauri::{AppHandle, State};

#[cfg(not(any(target_os = "android", target_os = "ios")))]
use bododownload_lan::{Host, HostConfig, PairedPeer};

const DEFAULT_RESERVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
type Result<T> = std::result::Result<T, ApiError>;

pub(crate) struct Devices {
    registry: DeviceRegistry,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    receiver: tokio::sync::Mutex<Option<Host>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeviceInfo {
    id: String,
    device_name: String,
    address: SocketAddrV4,
}

impl From<&PairedDevice> for DeviceInfo {
    fn from(device: &PairedDevice) -> Self {
        Self {
            id: device.peer_id.clone(),
            device_name: device.device_name.clone(),
            address: device.address,
        }
    }
}

impl Devices {
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self {
            registry: DeviceRegistry::new(directory.join("lan")),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            receiver: tokio::sync::Mutex::new(None),
        }
    }

    fn client(&self, id: &str) -> Result<Client> {
        self.registry.client(id).map_err(ipc_error)
    }
}

fn ipc_error(error: LanError) -> ApiError {
    error.api_error()
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub(crate) async fn lan_start_host(
    app: AppHandle,
    engine: State<'_, Engine>,
    devices: State<'_, Devices>,
    bind: SocketAddrV4,
    device_name: String,
    reserve_bytes: Option<u64>,
    destination: Option<PathBuf>,
) -> Result<SocketAddrV4> {
    let destination = local_destination(&app, destination)?;
    let mut receiver = devices.receiver.lock().await;
    if receiver.is_some() {
        return Err(ipc_error(LanError::Conflict));
    }
    let host = Host::start(
        engine.inner().clone(),
        HostConfig {
            bind,
            destination,
            state_directory: devices.registry.directory().join("host"),
            device_name,
            reserve_bytes: reserve_bytes.unwrap_or(DEFAULT_RESERVE_BYTES),
        },
    )
    .await
    .map_err(ipc_error)?;
    let address = host.local_addr();
    *receiver = Some(host);
    Ok(address)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub(crate) async fn lan_stop_host(devices: State<'_, Devices>) -> Result<()> {
    let mut receiver = devices.receiver.lock().await;
    if let Some(host) = receiver.take() {
        host.stop().await.map_err(ipc_error)?;
    }
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub(crate) async fn lan_create_invite(
    devices: State<'_, Devices>,
    allow_copy: Option<bool>,
) -> Result<PairingInvite> {
    devices
        .receiver
        .lock()
        .await
        .as_ref()
        .ok_or_else(|| ipc_error(LanError::Unavailable))?
        .invite(allow_copy.unwrap_or(false))
        .map_err(ipc_error)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub(crate) async fn lan_list_incoming_peers(
    devices: State<'_, Devices>,
) -> Result<Vec<PairedPeer>> {
    devices
        .receiver
        .lock()
        .await
        .as_ref()
        .ok_or_else(|| ipc_error(LanError::Unavailable))?
        .peers()
        .map_err(ipc_error)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub(crate) async fn lan_revoke_peer(devices: State<'_, Devices>, peer_id: String) -> Result<bool> {
    devices
        .receiver
        .lock()
        .await
        .as_ref()
        .ok_or_else(|| ipc_error(LanError::Unavailable))?
        .revoke(&peer_id)
        .map_err(ipc_error)
}

#[tauri::command]
pub(crate) async fn lan_pair_device(
    devices: State<'_, Devices>,
    invite: PairingInvite,
    device_name: String,
) -> Result<DeviceInfo> {
    let device = bododownload_lan::pair(invite, device_name)
        .await
        .map_err(ipc_error)?;
    devices.registry.remember(device).map_err(ipc_error)
}

#[tauri::command]
pub(crate) fn lan_list_devices(devices: State<'_, Devices>) -> Result<Vec<DeviceInfo>> {
    devices.registry.list().map_err(ipc_error)
}

#[tauri::command]
pub(crate) fn lan_forget_device(devices: State<'_, Devices>, device_id: String) -> Result<bool> {
    devices.registry.forget(&device_id).map_err(ipc_error)
}

#[tauri::command]
pub(crate) async fn lan_device_space(
    devices: State<'_, Devices>,
    device_id: String,
) -> Result<SpaceStatus> {
    devices
        .client(&device_id)?
        .status()
        .await
        .map_err(ipc_error)
}

#[tauri::command]
pub(crate) async fn lan_probe_download_size(
    devices: State<'_, Devices>,
    device_id: String,
    url: String,
) -> Result<Option<u64>> {
    devices
        .client(&device_id)?
        .probe_size(&url)
        .await
        .map_err(ipc_error)
}

#[tauri::command]
pub(crate) async fn lan_send_download(
    devices: State<'_, Devices>,
    device_id: String,
    request: RemoteRequest,
) -> Result<RemoteDownload> {
    devices
        .client(&device_id)?
        .submit(request)
        .await
        .map_err(ipc_error)
}

#[tauri::command]
pub(crate) async fn lan_remote_download(
    devices: State<'_, Devices>,
    device_id: String,
    download_id: String,
) -> Result<RemoteDownload> {
    devices
        .client(&device_id)?
        .download(&download_id)
        .await
        .map_err(ipc_error)
}

#[tauri::command]
pub(crate) async fn lan_find_local_copy(
    engine: State<'_, Engine>,
    query: CopyQuery,
) -> Result<Option<KnownCopy>> {
    bododownload_lan::find_local_copy(&engine, query)
        .await
        .map_err(ipc_error)
}

#[tauri::command]
pub(crate) async fn lan_find_peer_copy(
    devices: State<'_, Devices>,
    device_id: String,
    query: CopyQuery,
) -> Result<Option<KnownCopy>> {
    devices
        .client(&device_id)?
        .find_copy(query)
        .await
        .map_err(ipc_error)
}

#[tauri::command]
pub(crate) async fn lan_save_peer_copy(
    app: AppHandle,
    devices: State<'_, Devices>,
    device_id: String,
    copy: KnownCopy,
    destination: Option<PathBuf>,
) -> Result<SavedCopy> {
    let directory = local_destination(&app, destination)?;
    bododownload_lan::save_peer_copy(
        &devices.client(&device_id)?,
        copy,
        &directory,
        DEFAULT_RESERVE_BYTES,
    )
    .await
    .map_err(ipc_error)
}

fn local_destination(app: &AppHandle, destination: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = destination {
        if !path.is_absolute() {
            return Err(ipc_error(LanError::InvalidInput(
                "Choose an absolute destination path.".into(),
            )));
        }
        return Ok(path);
    }
    super::paths::download_directory(app).map_err(|error| ipc_error(LanError::InvalidInput(error)))
}

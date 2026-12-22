#[path = "../../../crates/slint-app/src/network/devices.rs"]
mod devices;

use bododownload_engine::Engine;
use bododownload_lan::{
    ApiError, Client, CopyQuery, Host, HostConfig, KnownCopy, LanError, PairedDevice, PairedPeer,
    PairingInvite, RemoteDownload, RemoteRequest, SavedCopy, SpaceStatus,
};
use devices::DeviceRegistry;
use serde::Serialize;
use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

const DEFAULT_RESERVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Paired devices remember the receiver's address, so it listens on the same port every time.
const RECEIVE_PORT: u16 = 47631;
const RECEIVE_FILE: &str = "receive.json";
type Result<T> = std::result::Result<T, ApiError>;

pub(crate) struct Devices {
    registry: Arc<DeviceRegistry>,
    receiver: tokio::sync::Mutex<Option<Host>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeviceInfo {
    id: String,
    local_peer_id: Option<String>,
    device_name: String,
    address: SocketAddrV4,
}

impl From<&PairedDevice> for DeviceInfo {
    fn from(device: &PairedDevice) -> Self {
        Self {
            id: device.peer_id.clone(),
            local_peer_id: device.local_peer_id.clone(),
            device_name: device.device_name.clone(),
            address: device.address,
        }
    }
}

impl Devices {
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self {
            registry: Arc::new(DeviceRegistry::new(directory.join("lan"))),
            receiver: tokio::sync::Mutex::new(None),
        }
    }

    fn client(&self, id: &str) -> Result<Client> {
        self.registry.client(id).map_err(ipc_error)
    }
}

/// The address this device has on the local network: the one the OS would use to reach a
/// private address. Connecting a UDP socket sends nothing.
fn local_address() -> Option<std::net::Ipv4Addr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.168.255.254:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if ip.is_private() || ip.is_link_local() => Some(ip),
        _ => None,
    }
}

/// The name other devices see for this one.
#[tauri::command]
pub(crate) fn lan_device_name() -> String {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        if cfg!(target_os = "ios") {
            "iOS device".into()
        } else {
            "Android phone".into()
        }
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let host = gethostname::gethostname().to_string_lossy().into_owned();
        let name = host
            .trim_end_matches(".local")
            .trim_end_matches(".lan")
            .replace('-', " ");
        if name.trim().is_empty() || name == "localhost" {
            if cfg!(target_os = "macos") {
                "Mac".into()
            } else if cfg!(windows) {
                "Windows PC".into()
            } else {
                "Linux PC".into()
            }
        } else {
            name
        }
    }
}

#[derive(Clone, Default, serde::Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReceiveSetting {
    enabled: bool,
    destination: Option<PathBuf>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReceiveStatus {
    enabled: bool,
    running: bool,
    address: Option<SocketAddrV4>,
    destination: Option<PathBuf>,
    device_name: String,
    error: Option<String>,
}

impl Devices {
    fn receive_setting(&self) -> ReceiveSetting {
        std::fs::read(self.registry.directory().join(RECEIVE_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save_receive_setting(&self, setting: &ReceiveSetting) -> std::io::Result<()> {
        let directory = self.registry.directory();
        std::fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(file.as_file_mut(), setting)?;
        file.as_file().sync_all()?;
        file.persist(directory.join(RECEIVE_FILE))
            .map_err(|error| error.error)?;
        Ok(())
    }

    async fn start_receiving(
        &self,
        app: &AppHandle,
        engine: &Engine,
        setting: &ReceiveSetting,
    ) -> Result<SocketAddrV4> {
        let mut receiver = self.receiver.lock().await;
        if let Some(host) = receiver.take() {
            host.stop().await.map_err(ipc_error)?;
        }
        let ip = local_address().ok_or_else(|| {
            ipc_error(LanError::InvalidInput(
                "Connect to Wi-Fi or a local network first.".into(),
            ))
        })?;
        let host = Host::start(
            engine.clone(),
            HostConfig {
                bind: SocketAddrV4::new(ip, RECEIVE_PORT),
                destination: local_destination(app, setting.destination.clone())?,
                state_directory: self.registry.directory().join("host"),
                device_name: lan_device_name(),
                reserve_bytes: DEFAULT_RESERVE_BYTES,
            },
        )
        .await
        .map_err(ipc_error)?;
        let address = host.local_addr();
        #[cfg(windows)]
        crate::desktop::native_queue::observe_receiver(app.clone(), host.accepted_downloads());
        #[cfg(target_os = "android")]
        {
            let mut accepted = host.accepted_downloads();
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                while accepted.changed().await.is_ok() {
                    crate::android::keep_transfers_active(&handle);
                }
            });
        }
        *receiver = Some(host);
        Ok(address)
    }

    /// Turns receiving back on at launch when the person left it on.
    pub(crate) async fn resume_receiving(&self, app: &AppHandle, engine: &Engine) {
        let setting = self.receive_setting();
        if setting.enabled && reach_network(app, false).await.is_ok() {
            if let Err(error) = self.start_receiving(app, engine, &setting).await {
                eprintln!("Could not receive from paired devices: {error}");
            }
        }
    }

    async fn receive_status(&self, error: Option<String>) -> ReceiveStatus {
        let setting = self.receive_setting();
        let receiver = self.receiver.lock().await;
        ReceiveStatus {
            enabled: setting.enabled,
            running: receiver.is_some(),
            address: receiver.as_ref().map(Host::local_addr),
            destination: setting.destination,
            device_name: lan_device_name(),
            error,
        }
    }
}

#[tauri::command]
pub(crate) async fn lan_receive_status(devices: State<'_, Devices>) -> Result<ReceiveStatus> {
    Ok(devices.receive_status(None).await)
}

/// Turns receiving on or off, or changes where received files go, and remembers it.
#[tauri::command]
pub(crate) async fn lan_set_receiving(
    app: AppHandle,
    engine: State<'_, Engine>,
    devices: State<'_, Devices>,
    enabled: bool,
    destination: Option<PathBuf>,
) -> Result<ReceiveStatus> {
    if enabled {
        reach_network(&app, true).await?;
    }
    #[cfg(mobile)]
    if destination.is_some() {
        return Err(ipc_error(LanError::InvalidInput(
            "Received downloads use app storage.".into(),
        )));
    }
    let mut setting = devices.receive_setting();
    setting.enabled = enabled;
    if destination.is_some() {
        setting.destination = destination;
    }
    devices
        .save_receive_setting(&setting)
        .map_err(|error| ipc_error(LanError::Io(error)))?;
    let mut error = None;
    if enabled {
        if let Err(failure) = devices.start_receiving(&app, &engine, &setting).await {
            error = Some(failure.message);
        }
    } else if let Some(host) = devices.receiver.lock().await.take() {
        host.stop().await.map_err(ipc_error)?;
    }
    Ok(devices.receive_status(error).await)
}

fn ipc_error(error: LanError) -> ApiError {
    error.api_error()
}

/// Android 17 keeps apps off the local network until the person allows it. `ask` is for
/// something the person just did, where the system dialog may appear; background checks only
/// look, so a poll never puts a dialog on screen.
async fn reach_network(app: &AppHandle, ask: bool) -> Result<()> {
    #[cfg(target_os = "android")]
    if !crate::android::local_network(app, ask).await {
        return Err(ipc_error(LanError::InvalidInput(
            "BodoDownload needs local network access to pair with your devices. Allow it in \
             Android Settings › Apps › BodoDownload › Permissions."
                .into(),
        )));
    }
    #[cfg(not(target_os = "android"))]
    let _ = (app, ask);
    Ok(())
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
    #[cfg(windows)]
    crate::desktop::native_queue::observe_receiver(app.clone(), host.accepted_downloads());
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

#[tauri::command]
pub(crate) async fn lan_create_invite(
    app: AppHandle,
    devices: State<'_, Devices>,
    allow_copy: Option<bool>,
) -> Result<PairingInvite> {
    let registry = devices.registry.clone();
    devices
        .receiver
        .lock()
        .await
        .as_ref()
        .ok_or_else(|| ipc_error(LanError::Unavailable))?
        .invite_with_return(allow_copy.unwrap_or(false), move |peer_id, device| {
            let result = device.map(|device| registry.remember(device)).transpose();
            let _ = app.emit_to("main", "lan-devices-changed", peer_id);
            result.map(|_| ())
        })
        .map_err(ipc_error)
}

#[tauri::command]
pub(crate) async fn lan_list_incoming_peers(
    devices: State<'_, Devices>,
) -> Result<Vec<PairedPeer>> {
    let receiver = devices.receiver.lock().await;
    match receiver.as_ref() {
        Some(host) => host.peers(),
        None => Host::saved_peers(&devices.registry.directory().join("host")),
    }
    .map_err(ipc_error)
}

#[tauri::command]
pub(crate) async fn lan_revoke_peer(devices: State<'_, Devices>, peer_id: String) -> Result<bool> {
    let receiver = devices.receiver.lock().await;
    match receiver.as_ref() {
        Some(host) => host.revoke(&peer_id),
        None => Host::revoke_saved(&devices.registry.directory().join("host"), &peer_id),
    }
    .map_err(ipc_error)
}

#[tauri::command]
pub(crate) async fn lan_pair_device(
    app: AppHandle,
    devices: State<'_, Devices>,
    invite: PairingInvite,
    device_name: String,
    both_ways: Option<bool>,
) -> Result<DeviceInfo> {
    reach_network(&app, true).await?;
    // Only issue a return invitation after an explicit opt-in on this device.
    // Release the receiver lock before waiting for the other app to call us.
    let previous = devices.registry.existing(&invite).map_err(ipc_error)?;
    let back = if both_ways.unwrap_or(false) {
        let receiver = devices.receiver.lock().await;
        let host = receiver
            .as_ref()
            .ok_or_else(|| ipc_error(LanError::Unavailable))?;
        if host.local_addr() == invite.address {
            return Err(ipc_error(LanError::InvalidInput(
                "Use the other device’s code.".into(),
            )));
        }
        let local_peer = previous
            .as_ref()
            .and_then(|device| device.local_peer_id.as_deref());
        Some(
            host.return_invite(*invite.address.ip(), local_peer)
                .map_err(ipc_error)?,
        )
    } else {
        None
    };
    let device = bododownload_lan::pair_with_return(invite, device_name, back, previous.as_ref())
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
    app: AppHandle,
    devices: State<'_, Devices>,
    device_id: String,
) -> Result<SpaceStatus> {
    reach_network(&app, false).await?;
    devices
        .client(&device_id)?
        .status()
        .await
        .map_err(ipc_error)
}

#[tauri::command]
pub(crate) async fn lan_probe_download_size(
    app: AppHandle,
    devices: State<'_, Devices>,
    device_id: String,
    url: String,
) -> Result<Option<u64>> {
    reach_network(&app, true).await?;
    devices
        .client(&device_id)?
        .probe_size(&url)
        .await
        .map_err(ipc_error)
}

#[tauri::command]
pub(crate) async fn lan_send_download(
    app: AppHandle,
    devices: State<'_, Devices>,
    device_id: String,
    request: RemoteRequest,
) -> Result<RemoteDownload> {
    reach_network(&app, true).await?;
    devices
        .client(&device_id)?
        .submit(request)
        .await
        .map_err(ipc_error)
}

#[tauri::command]
pub(crate) async fn lan_remote_download(
    app: AppHandle,
    devices: State<'_, Devices>,
    device_id: String,
    download_id: String,
) -> Result<RemoteDownload> {
    reach_network(&app, false).await?;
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
    app: AppHandle,
    devices: State<'_, Devices>,
    device_id: String,
    query: CopyQuery,
) -> Result<Option<KnownCopy>> {
    reach_network(&app, true).await?;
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
    reach_network(&app, true).await?;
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
    #[cfg(mobile)]
    let _ = destination;
    #[cfg(desktop)]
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

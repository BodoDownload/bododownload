//! OS-independent bridge to the same LAN host, client and peer registry as the installed app.
use crate::{platform, projection, App, Peer, Sent, Session};
use bododownload_engine::Engine;
use bododownload_lan::{
    Host, HostConfig, PairedDevice, PairingInvite, RemoteDownload, RemoteRequest,
};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Image, Model, Rgb8Pixel, SharedPixelBuffer};
use std::{
    net::{SocketAddrV4, UdpSocket},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::Mutex;

#[path = "../../../src-tauri/src/lan/devices.rs"]
mod devices;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
struct DeviceInfo {
    id: String,
    name: String,
    local: Option<String>,
    address: SocketAddrV4,
}
impl From<&PairedDevice> for DeviceInfo {
    fn from(d: &PairedDevice) -> Self {
        Self {
            id: d.peer_id.clone(),
            name: d.device_name.clone(),
            local: d.local_peer_id.clone(),
            address: d.address,
        }
    }
}

fn name() -> String {
    #[cfg(target_os = "android")]
    return "Android phone".into();
    #[cfg(target_os = "ios")]
    return "iOS device".into();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    gethostname::gethostname()
        .to_string_lossy()
        .trim_end_matches(".local")
        .trim_end_matches(".lan")
        .replace('-', " ")
}

fn parse(text: &str) -> Result<PairingInvite> {
    let mut fields = text.split_whitespace();
    let invalid = "Paste the pairing code from the other device.";
    if text.len() > 8192 || fields.next() != Some("BODO1") {
        return Err(invalid.into());
    }
    let endpoint = fields.next().ok_or(invalid)?;
    let (address, certificate_ip) = match endpoint.split_once('@') {
        Some((address, ip)) => (address, Some(ip.parse()?)),
        None => (endpoint, None),
    };
    let address = address.parse::<SocketAddrV4>()?;
    let token = fields.next().ok_or(invalid)?;
    let certificate = fields.collect::<String>();
    if token.len() < 20
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        || certificate.len() < 40
        || !certificate
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
    {
        return Err(invalid.into());
    }
    Ok(PairingInvite {
        address,
        certificate_ip,
        token: token.into(),
        certificate,
    })
}
fn qr(text: &str) -> Result<Image> {
    let code = qrcode::QrCode::new(text.as_bytes())?;
    let side = code.width();
    let size = (side + 8) * 4;
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(size as u32, size as u32);
    for (i, pixel) in buffer.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i % size) / 4, (i / size) / 4);
        let ink = (4..side + 4).contains(&x)
            && (4..side + 4).contains(&y)
            && code[(x - 4, y - 4)] == qrcode::Color::Dark;
        *pixel = if ink {
            Rgb8Pixel::new(17, 17, 16)
        } else {
            Rgb8Pixel::new(255, 255, 255)
        };
    }
    Ok(Image::from_rgb8(buffer))
}

#[derive(Serialize, Deserialize, Default)]
struct Config {
    enabled: bool,
    destination: Option<PathBuf>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Job {
    peer: String,
    name: String,
    last: RemoteDownload,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tracking_error: Option<TrackingError>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
enum TrackingError {
    Removed,
    Revoked,
}

impl Job {
    fn pending(&self) -> bool {
        use bododownload_engine::DownloadState::*;
        self.tracking_error.is_none() && !matches!(self.last.state, Completed | Failed | Canceled)
    }

    fn note(&self) -> String {
        match self.tracking_error {
            Some(TrackingError::Removed) => format!("{} · No longer listed", self.name),
            Some(TrackingError::Revoked) => format!("{} · Access revoked", self.name),
            None => format!(
                "{} · {:?} · {}",
                self.name,
                self.last.state,
                projection::units(self.last.bytes_written)
            ),
        }
    }
}

type View = (
    Vec<DeviceInfo>,
    Vec<bododownload_lan::PairedPeer>,
    Vec<Job>,
    bool,
    PathBuf,
);
struct Network {
    registry: Arc<devices::DeviceRegistry>,
    engine: Engine,
    downloads: PathBuf,
    receiver: Mutex<Option<Host>>,
    jobs: Mutex<Vec<Job>>,
    unresolved: Mutex<Option<Submission>>,
    ui: slint::Weak<App>,
}
fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    let dir = path.parent().ok_or("Missing configuration directory")?;
    std::fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(file.as_file_mut(), value)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}
impl Network {
    fn config(&self) -> Result<Config> {
        let file = self.registry.directory().join("receive.json");
        Ok(if file.exists() {
            serde_json::from_slice(&std::fs::read(file)?)?
        } else {
            Config::default()
        })
    }
    fn destination(&self, config: &Config) -> PathBuf {
        if platform::MOBILE {
            return self.downloads.clone();
        }
        config
            .destination
            .clone()
            .unwrap_or_else(|| self.downloads.clone())
    }
    fn local_ip() -> Result<std::net::Ipv4Addr> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.connect("192.168.255.254:9")?;
        let std::net::IpAddr::V4(ip) = socket.local_addr()?.ip() else {
            return Err("Connect to a local network.".into());
        };
        if !ip.is_private() && !ip.is_link_local() {
            return Err("Connect to a private network first.".into());
        }
        Ok(ip)
    }
    async fn receive(&self, config: Config) -> Result<()> {
        let mut lock = self.receiver.lock().await;
        self.bind(&mut lock, config).await
    }
    async fn bind(&self, lock: &mut Option<Host>, config: Config) -> Result<()> {
        let path = self.registry.directory().join("receive.json");
        if !config.enabled {
            save(&path, &config)?;
            if let Some(old) = lock.take() {
                old.stop().await?;
            }
            return Ok(());
        }
        let destination = self.destination(&config).canonicalize()?;
        let ip = Self::local_ip()?;
        if let Some(old) = lock.take() {
            old.stop().await?;
        }
        let host = Host::start(
            self.engine.clone(),
            HostConfig {
                bind: SocketAddrV4::new(ip, 47631),
                destination,
                state_directory: self.registry.directory().join("host"),
                device_name: name(),
                reserve_bytes: 2 * 1024 * 1024 * 1024,
            },
        )
        .await?;
        save(&path, &config)?;
        let mut arrivals = host.accepted_downloads();
        let ui = self.ui.clone();
        tokio::spawn(async move {
            while arrivals.changed().await.is_ok() {
                if ui
                    .upgrade_in_event_loop(|app| {
                        app.global::<Session>()
                            .invoke_act("refresh".into(), "".into())
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        *lock = Some(host);
        Ok(())
    }
    /// Check for DHCP changes without running any network discovery while idle.
    /// Read the preference under the receiver lock so Disable always wins.
    async fn rebind_if_moved(&self) -> Result<()> {
        let mut host = self.receiver.lock().await;
        let config = self.config()?;
        if !config.enabled {
            return Ok(());
        }
        let ip = Self::local_ip().ok();
        if host.as_ref().map(|host| *host.local_addr().ip()) == ip {
            return Ok(());
        }
        if let Some(old) = host.take() {
            old.stop().await?;
        }
        let result = if ip.is_some() {
            self.bind(&mut host, config).await
        } else {
            Ok(())
        };
        drop(host);
        let view = self.view().await?;
        let _ = self.ui.upgrade_in_event_loop(move |app| {
            let s = app.global::<Session>();
            s.set_invite("".into());
            show(&s, view);
        });
        result
    }
    async fn view(&self) -> Result<View> {
        let lock = self.receiver.lock().await;
        let peers = match lock.as_ref() {
            Some(host) => host.peers()?,
            None => Host::saved_peers(&self.registry.directory().join("host"))?,
        };
        Ok((
            self.registry.list()?,
            peers,
            self.jobs.lock().await.clone(),
            lock.is_some(),
            self.destination(&self.config()?),
        ))
    }
    async fn pair(&self, code: &str, both: bool) -> Result<()> {
        let invite = parse(code)?;
        let old = self.registry.existing(&invite)?;
        let back = if both {
            if self.receiver.lock().await.is_none() {
                self.receive(Config {
                    enabled: true,
                    ..self.config()?
                })
                .await?;
            }
            let receiver = self.receiver.lock().await;
            let host = receiver.as_ref().ok_or("Turn on receiving first.")?;
            if host.local_addr() == invite.address {
                return Err("Use the other device’s code.".into());
            }
            Some(host.return_invite(
                *invite.address.ip(),
                old.as_ref().and_then(|d| d.local_peer_id.as_deref()),
            )?)
        } else {
            None
        };
        let device = bododownload_lan::pair_with_return(invite, name(), back, old.as_ref()).await?;
        let paired = self.registry.remember(device)?;
        self.resume_tracking(&paired.id).await
    }
    async fn resume_tracking(&self, peer: &str) -> Result<()> {
        let mut jobs = self.jobs.lock().await;
        let mut changed = false;
        for job in jobs.iter_mut() {
            if job.peer == peer && matches!(job.tracking_error, Some(TrackingError::Revoked)) {
                job.tracking_error = None;
                changed = true;
            }
        }
        if changed {
            save(&self.registry.directory().join("sent.json"), &*jobs)?;
        }
        Ok(())
    }
    async fn invite(&self, allow_copy: bool) -> Result<String> {
        if self.receiver.lock().await.is_none() {
            self.receive(Config {
                enabled: true,
                ..self.config()?
            })
            .await?;
        }
        let guard = self.receiver.lock().await;
        let host = guard.as_ref().ok_or("Turn on receiving first.")?;
        let registry = self.registry.clone();
        let ui = self.ui.clone();
        let invite = host.invite_with_return(allow_copy, move |_, device| {
            let renewed = match device {
                Some(d) => registry.remember(d)?.id,
                None => String::new(),
            };
            let _ = ui.upgrade_in_event_loop(move |app| {
                let s = app.global::<Session>();
                s.set_invite("".into());
                s.invoke_network("refresh".into(), renewed.into());
                if s.get_opened() && s.get_panel() == "Pair a device" {
                    s.invoke_dismiss();
                }
                s.invoke_act("error".into(), "Device paired".into());
            });
            Ok(())
        })?;
        let mut endpoint = invite.address.to_string();
        if let Some(ip) = invite.certificate_ip {
            endpoint.push('@');
            endpoint.push_str(&ip.to_string());
        }
        Ok(format!(
            "BODO1 {} {} {}",
            endpoint, invite.token, invite.certificate
        ))
    }
    async fn connected(
        &self,
        id: &str,
    ) -> std::result::Result<
        (bododownload_lan::Client, bododownload_lan::SpaceStatus),
        bododownload_lan::LanError,
    > {
        use bododownload_lan::LanError;
        let client = self.registry.client(id)?;
        match tokio::time::timeout(Duration::from_secs(3), client.status()).await {
            Ok(Ok(status)) => Ok((client, status)),
            Ok(Err(LanError::Remote(error))) if error.code == "unauthorized" => {
                Err(LanError::Unauthorized)
            }
            Ok(Err(LanError::Network(_))) | Err(_) => self.registry.reconnect(id).await,
            Ok(Err(error)) => Err(error),
        }
    }
    async fn send(&self, draft: &Draft) -> Result<()> {
        let peer = draft.target.as_str();
        let devices = self.registry.list()?;
        let device = devices
            .iter()
            .find(|d| d.id == peer)
            .ok_or("Select a paired device.")?;
        let (client, _) = self.connected(peer).await?;
        // A timeout can follow a successful admission. Replay the exact same
        // name and size even if the origin has since rotated them.
        let mut unresolved = self.unresolved.lock().await;
        let submission = match unresolved.take().filter(|p| p.draft == draft.fingerprint()) {
            Some(previous) => previous,
            None => draft.resolve(&client).await?,
        };
        let request = RemoteRequest {
            request_id: draft.key.clone(),
            url: draft.link.clone(),
            file_name: submission.file_name.clone(),
            size_bytes: submission.size_bytes,
        };
        let result = match client.submit(request).await {
            Ok(last) => self.track(peer, device.name.clone(), last).await,
            Err(e @ bododownload_lan::LanError::Remote(_)) => return Err(e.into()),
            Err(e) => Err(e.into()),
        };
        if result.is_err() && self.registry.paired(peer).is_ok() {
            *unresolved = Some(submission);
        }
        result
    }
    async fn handoff(&self, peer: &str, id: &str) -> Result<()> {
        self.connected(peer).await?;
        let device = self.registry.paired(peer)?;
        let last = device.send_handoff(&self.engine, id).await?;
        self.track(peer, device.device_name, last).await
    }
    async fn track(&self, peer: &str, name: String, last: RemoteDownload) -> Result<()> {
        let mut jobs = self.jobs.lock().await;
        // A remote response can arrive after Forget finished. Check under
        // the same lock as removal before saving any returned file details.
        self.registry.paired(peer)?;
        let state = last.state;
        jobs.retain(|job| job.peer != peer || job.last.id != last.id);
        jobs.insert(
            0,
            Job {
                peer: peer.into(),
                name,
                last,
                tracking_error: None,
            },
        );
        save(&self.registry.directory().join("sent.json"), &*jobs)?;
        // Replaying an idempotent request returns the existing job, even if
        // it has already stopped. Keep the receipt but don't announce success.
        use bododownload_engine::DownloadState;
        match state {
            DownloadState::Failed => {
                Err("Download failed on the paired device. Check it there.".into())
            }
            DownloadState::Canceled => Err(
                "Download canceled on the paired device. Remove it there before sending again."
                    .into(),
            ),
            _ => Ok(()),
        }
    }
    async fn action(&self, cmd: &str, id: &str, both: bool, allow: bool) -> Result<String> {
        match cmd {
            "start" => {
                let setting = self.config()?;
                if setting.enabled {
                    self.receive(setting).await?;
                }
            }
            "refresh" if !id.is_empty() => self.resume_tracking(id).await?,
            "refresh" => (),
            "enable" | "disable" => {
                self.receive(Config {
                    enabled: cmd == "enable",
                    ..self.config()?
                })
                .await?
            }
            "folder" if !platform::MOBILE => {
                self.receive(Config {
                    enabled: true,
                    destination: Some(id.into()),
                })
                .await?
            }
            "pair" => self.pair(id, both).await?,
            "invite" => return self.invite(allow).await,
            "remove" => {
                let outgoing = self.registry.list()?.into_iter().find(|d| d.id == id);
                let incoming = match &outgoing {
                    Some(d) => d.local.clone(),
                    None => Some(id.into()),
                };
                if let Some(peer) = incoming {
                    let lock = self.receiver.lock().await;
                    match lock.as_ref() {
                        Some(host) => host.revoke(&peer)?,
                        None => Host::revoke_saved(&self.registry.directory().join("host"), &peer)?,
                    };
                }
                if outgoing.is_some() {
                    self.registry.forget(id)?;
                }
                let mut jobs = self.jobs.lock().await;
                jobs.retain(|j| j.peer != id);
                save(&self.registry.directory().join("sent.json"), &*jobs)?;
            }
            "hide" => {
                let mut jobs = self.jobs.lock().await;
                jobs.retain(|j| j.last.id != id);
                save(&self.registry.directory().join("sent.json"), &*jobs)?;
            }
            "poll" => {
                use bododownload_lan::LanError;
                let pending: Vec<_> = self
                    .jobs
                    .lock()
                    .await
                    .iter()
                    .filter(|job| job.pending())
                    .map(|job| (job.peer.clone(), job.last.id.clone()))
                    .collect();
                let mut unreachable = std::collections::HashSet::new();
                for (peer, id) in pending {
                    if unreachable.contains(&peer) {
                        continue;
                    }
                    let previous = self.registry.paired(&peer).ok();
                    let update = match self.remote_status(&peer, &id).await {
                        Ok(download) => Ok(download),
                        Err(LanError::Remote(error)) if error.code == "not_found" => {
                            Err(TrackingError::Removed)
                        }
                        Err(LanError::Remote(error))
                            if error.code == "unauthorized" || error.code == "forbidden" =>
                        {
                            Err(TrackingError::Revoked)
                        }
                        Err(LanError::Unauthorized | LanError::Forbidden | LanError::NotFound) => {
                            Err(TrackingError::Revoked)
                        }
                        Err(_) => {
                            // A connection failure may clear when the device
                            // wakes. Discover it at most once per polling cycle.
                            unreachable.insert(peer);
                            continue;
                        }
                    };
                    self.apply_poll(&peer, &id, previous.as_ref(), update)
                        .await?;
                }
            }
            _ => return Err("Unknown device command".into()),
        }
        Ok(String::new())
    }

    async fn apply_poll(
        &self,
        peer: &str,
        id: &str,
        previous: Option<&PairedDevice>,
        update: std::result::Result<RemoteDownload, TrackingError>,
    ) -> Result<()> {
        let mut jobs = self.jobs.lock().await;
        // A successful renewal keeps the peer ID, but invalidates old requests.
        // A concurrent rediscovery can also invalidate the old address.
        match (previous, self.registry.paired(peer)) {
            (Some(old), Ok(current)) if current_reply(old, &current, update.is_ok()) => {}
            (None, Err(bododownload_lan::LanError::NotFound)) => {}
            _ => return Ok(()),
        }
        if let Some(found) = jobs
            .iter_mut()
            .find(|j| j.peer == peer && j.last.id == id && j.pending())
        {
            match update {
                Ok(download) => found.last = download,
                Err(issue) => found.tracking_error = Some(issue),
            }
            if !found.pending() {
                save(&self.registry.directory().join("sent.json"), &*jobs)?;
            }
        }
        Ok(())
    }

    async fn remote_status(
        &self,
        peer: &str,
        id: &str,
    ) -> std::result::Result<RemoteDownload, bododownload_lan::LanError> {
        use bododownload_lan::LanError;
        let client = self.registry.client(peer)?;
        let timeout = Duration::from_secs(4);
        match tokio::time::timeout(timeout, client.download(id)).await {
            Ok(Err(LanError::Network(_))) | Err(_) => {
                let (client, _) = self.registry.reconnect(peer).await?;
                tokio::time::timeout(timeout, client.download(id))
                    .await
                    .map_err(|_| LanError::Unavailable)?
            }
            Ok(result) => result,
        }
    }
}
fn phone(name: &str) -> bool {
    let name = name.to_lowercase();
    ["phone", "android", "ipad", "ios", "tablet"]
        .iter()
        .any(|s| name.contains(s))
}

// A successful authenticated rediscovery can update the address itself.
// Failures at the old address say nothing about the new one.
fn current_reply(old: &PairedDevice, current: &PairedDevice, success: bool) -> bool {
    current.token == old.token
        && current.certificate == old.certificate
        && (success || current.address == old.address)
}

async fn check_device(net: Arc<Network>, id: String) {
    let Ok(previous) = net.registry.paired(&id) else {
        return;
    };
    let result = net.connected(&id).await.map(|(_, status)| status);
    let Ok(current) = net.registry.paired(&id) else {
        return;
    };
    if !current_reply(&previous, &current, result.is_ok()) {
        return;
    }
    let address = current.address;
    let (available, problem) = match result {
        Ok(status) => (projection::units(status.available_bytes), ""),
        Err(bododownload_lan::LanError::Unauthorized) => {
            (String::new(), "Access revoked. Remove it and pair again.")
        }
        Err(_) => (String::new(), "Not reachable now"),
    };
    let _ = net.ui.upgrade_in_event_loop(move |app| {
        let s = app.global::<Session>();
        let mut peers: Vec<_> = s.get_peers().iter().collect();
        if let Some(peer) = peers.iter_mut().find(|p| p.outgoing && p.id == id.as_str()) {
            peer.address = address.to_string().into();
            peer.available = available.into();
            peer.problem = problem.into();
            crate::models::update(
                s.get_peers(),
                peers,
                |a, b| a.id == b.id,
                |m| s.set_peers(m),
            );
        }
    });
}

fn show(s: &Session, (devices, incoming, jobs, enabled, folder): View) {
    let mut peers: Vec<Peer> = devices
        .iter()
        .map(|d| Peer {
            id: d.id.as_str().into(),
            name: d.name.as_str().into(),
            address: d.address.to_string().into(),
            outgoing: true,
            phone: phone(&d.name),
            mutual: enabled
                && incoming
                    .iter()
                    .any(|p| Some(&p.peer_id) == d.local.as_ref()),
            ..Default::default()
        })
        .collect();
    for peer in &mut peers {
        if let Some(last) = s
            .get_peers()
            .iter()
            .find(|p| p.id == peer.id && p.address == peer.address)
        {
            peer.available = last.available;
            peer.problem = last.problem;
        }
    }
    crate::models::update(
        s.get_targets(),
        peers.clone(),
        |a, b| a.id == b.id,
        |m| s.set_targets(m),
    );
    for peer in incoming {
        if !devices
            .iter()
            .any(|d| d.local.as_ref() == Some(&peer.peer_id))
        {
            peers.push(Peer {
                id: peer.peer_id.into(),
                phone: phone(&peer.device_name),
                name: peer.device_name.into(),
                address: format!(
                    "{}{}",
                    if enabled {
                        "Sends here"
                    } else {
                        "Receiving off"
                    },
                    if peer.allow_copy {
                        ", can reuse files"
                    } else {
                        ""
                    }
                )
                .into(),
                ..Default::default()
            });
        }
    }
    crate::models::update(
        s.get_peers(),
        peers,
        |a, b| a.id == b.id,
        |m| s.set_peers(m),
    );
    s.set_receiving(enabled);
    s.set_receive_folder(folder.to_string_lossy().as_ref().into());
    s.set_track_sent(jobs.iter().any(Job::pending));
    let sent: Vec<_> = jobs
        .into_iter()
        .map(|job| {
            let note = job.note();
            let d = job.last;
            let pct = d
                .total_bytes
                .filter(|n| *n > 0)
                .map_or(0., |n| d.bytes_written as f32 / n as f32);
            Sent {
                id: d.id.into(),
                title: d.file_name.into(),
                note: note.into(),
                percent: pct.clamp(0., 1.),
            }
        })
        .collect();
    crate::models::update(s.get_sent(), sent, |a, b| a.id == b.id, |m| s.set_sent(m));
}
struct Submission {
    draft: u64,
    file_name: Option<String>,
    size_bytes: u64,
}

#[derive(PartialEq, Hash)]
struct Draft {
    link: String,
    name: String,
    target: String,
    key: String,
}

impl Draft {
    // Match one in-memory retry without retaining a potentially signed URL.
    fn fingerprint(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }

    async fn resolve(&self, client: &bododownload_lan::Client) -> Result<Submission> {
        let (size, file_name) = if self.name.is_empty() {
            let probe = client.probe_download(&self.link).await?;
            (probe.size_bytes, probe.file_name)
        } else {
            (
                client.probe_size(&self.link).await?,
                Some(self.name.clone()),
            )
        };
        let size_bytes = size
            .filter(|n| *n > 0)
            .ok_or("The server did not return a size. Download on this device instead.")?;
        Ok(Submission {
            draft: self.fingerprint(),
            file_name,
            size_bytes,
        })
    }

    fn read(s: &Session) -> Self {
        Self {
            link: s.get_link().trim().to_owned(),
            name: s.get_filename().trim().to_owned(),
            target: s.get_target().to_string(),
            key: s.get_request_id().to_string(),
        }
    }
}

fn sent(s: &Session, submitted: &Draft) {
    if s.get_request_id() != submitted.key.as_str() {
        return;
    }
    if Draft::read(s) != *submitted {
        s.set_request_id(s.invoke_new_id());
        return;
    }
    s.set_link("".into());
    s.invoke_dismiss();
    s.invoke_tab(false);
}

pub fn connect(app: &App, engine: Engine, state: &Path, downloads: PathBuf) {
    let directory = state.join("lan");
    let jobs = std::fs::read(directory.join("sent.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let net = Arc::new(Network {
        registry: Arc::new(devices::DeviceRegistry::new(directory)),
        engine,
        downloads,
        receiver: Mutex::new(None),
        jobs: Mutex::new(jobs),
        unresolved: Mutex::new(None),
        ui: app.as_weak(),
    });
    let s = app.global::<Session>();
    let weak_network = Arc::downgrade(&net);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            let Some(network) = weak_network.upgrade() else {
                break;
            };
            let _ = network.rebind_if_moved().await;
        }
    });
    let weak = app.as_weak();
    s.on_network(move |command, arg| {
        let Some(app) = weak.upgrade() else { return };
        let s = app.global::<Session>();
        let cmd = command.to_string();
        #[cfg(target_os = "android")]
        if cmd == "scan" {
            crate::android::dispatch("scan", "");
            return;
        }
        #[cfg(target_os = "ios")]
        if cmd == "scan" {
            crate::ios::scan();
            return;
        }
        let id = arg.to_string();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let id = if cmd == "folder" {
            let Some(dir) = rfd::FileDialog::new()
                .set_directory(s.get_receive_folder().as_str())
                .pick_folder()
            else {
                return;
            };
            #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
            if let Err(error) = crate::FOLDERS
                .with(|slot| slot.get().unwrap().remember(dir.to_string_lossy().as_ref()))
            {
                s.invoke_act("error".into(), error.into());
                return;
            }
            dir.to_string_lossy().into_owned()
        } else {
            id
        };
        let detail = s.get_detail().id.to_string();
        if cmd == "continue" && (s.get_network_busy() || s.get_busy() || detail.is_empty()) {
            return;
        }
        let sending = matches!(cmd.as_str(), "send" | "continue");
        let polling = cmd == "poll";
        if polling && s.get_polling() {
            return;
        }
        if polling {
            s.set_polling(true);
        } else {
            s.set_network_busy(true);
        }
        let (both, allow) = (s.get_both_ways(), s.get_allow_copy());
        let submitted = Draft::read(&s);
        if sending {
            s.set_busy(true);
        }
        let net = net.clone();
        tokio::spawn(async move {
            let result = if cmd == "send" {
                net.send(&submitted).await.map(|()| String::new())
            } else if cmd == "continue" {
                net.handoff(&id, &detail).await.map(|()| String::new())
            } else {
                net.action(&cmd, &id, both, allow).await
            };
            let view = net.view().await;
            let mut check = Vec::new();
            if matches!(cmd.as_str(), "refresh" | "pair" | "enable" | "disable") {
                if let Ok((devices, ..)) = &view {
                    check.extend(devices.iter().map(|d| d.id.clone()));
                }
            }
            let _ = net.ui.upgrade_in_event_loop(move |app| {
                let s = app.global::<Session>();
                if polling {
                    s.set_polling(false);
                } else {
                    s.set_network_busy(false);
                }
                if sending {
                    s.set_busy(false);
                }
                match view {
                    Ok(view) => show(&s, view),
                    Err(e) => s.invoke_act("error".into(), e.to_string().into()),
                }
                match result {
                    Ok(code)
                        if cmd == "invite"
                            && s.get_opened()
                            && s.get_panel() == "Pair a device"
                            && s.get_show_code() =>
                    {
                        match qr(&code) {
                            Ok(image) => {
                                s.set_qr(image);
                                s.set_invite(code.into());
                                s.set_expires(120);
                            }
                            Err(e) => s.invoke_act("error".into(), e.to_string().into()),
                        }
                    }
                    Ok(_) if cmd == "pair" => {
                        if s.get_opened() && s.get_panel() == "Pair a device" {
                            s.invoke_dismiss();
                        }
                        s.invoke_act("error".into(), "Device paired".into());
                    }
                    Ok(_) if cmd == "continue" => {
                        if s.get_opened()
                            && s.get_panel() == "Details"
                            && s.get_detail().id == detail.as_str()
                        {
                            s.invoke_cancel_setting();
                            s.invoke_dismiss();
                        }
                        s.invoke_act(
                            "error".into(),
                            "Sent to paired device. This copy stays paused.".into(),
                        );
                    }
                    Ok(_) if cmd == "send" => sent(&s, &submitted),
                    Err(e) => s.invoke_act("error".into(), e.to_string().into()),
                    _ => (),
                }
            });
            // Post the rows first so a fast peer cannot return before its row exists.
            for id in check {
                tokio::spawn(check_device(net.clone(), id));
            }
        });
    });
    s.on_new_id(|| uuid::Uuid::new_v4().to_string().into());
    let copy = app.as_weak();
    s.on_copy(move |text| {
        if let Some(app) = copy.upgrade() {
            app.invoke_copy_link(text);
        }
    });
    s.invoke_network("start".into(), "".into());
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn scanned(app: &App, text: String) {
    let s = app.global::<Session>();
    if s.get_panel() != "Pair a device"
        || !s.get_opened()
        || s.get_show_code()
        || s.get_network_busy()
    {
        return;
    }
    if text.is_empty() {
        s.invoke_act(
            "error".into(),
            "Allow the camera to scan the code, or paste the code instead.".into(),
        );
    } else if parse(&text).is_err() {
        s.invoke_act(
            "error".into(),
            "Scan the BodoDownload code from the other device.".into(),
        );
    } else {
        s.set_code(text.clone().into());
        s.invoke_network("pair".into(), text.into());
    }
}

#[cfg(test)]
mod tests;

//! Coordinate app state and device commands. The LAN crate owns the protocol.
mod commands;
mod devices;
mod pairing;
mod receiver;
mod submission;
mod tracking;
mod view;

use crate::{App, NetworkAction, Session};
use bododownload_engine::Engine;
use bododownload_lan::{Host, PairedDevice};
use serde::Serialize;
use slint::ComponentHandle;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::Mutex;

use commands::Request;
#[cfg(any(target_os = "android", target_os = "ios"))]
pub use pairing::scanned;
use submission::Submission;
use tracking::Job;
use view::{check_device, show, DeviceInfo};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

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
}

// A successful authenticated rediscovery can update the address itself.
// Failures at the old address say nothing about the new one.
fn current_reply(old: &PairedDevice, current: &PairedDevice, success: bool) -> bool {
    current.token == old.token
        && current.certificate == old.certificate
        && (success || current.address == old.address)
}

pub fn connect(app: &App, engine: Engine, state: &Path, downloads: PathBuf) {
    let directory = state.join("lan");
    let jobs = tracking::load(&directory);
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
        let Some(request) = Request::capture(&s, command, arg.to_string()) else {
            return;
        };
        request.set_busy(&s, true);
        let net = net.clone();
        tokio::spawn(async move {
            let result = request.run(&net).await;
            let view = net.view().await;
            let mut check = Vec::new();
            if request.check_devices() {
                if let Ok(view) = &view {
                    check.extend(view.devices.iter().map(|d| d.id.clone()));
                }
            }
            let _ = net.ui.upgrade_in_event_loop(move |app| {
                let s = app.global::<Session>();
                request.set_busy(&s, false);
                match view {
                    Ok(view) => show(&s, view),
                    Err(e) => s.invoke_act(crate::ActionId::Notify, e.to_string().into()),
                }
                request.finish(&s, result);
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
    s.invoke_network(NetworkAction::Start, "".into());
}

#[cfg(test)]
mod tests;

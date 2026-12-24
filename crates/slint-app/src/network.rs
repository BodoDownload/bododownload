//! Coordinate app state and device commands. The LAN crate owns the protocol.
mod address;
mod commands;
mod devices;
mod discovery;
mod pairing;
mod receiver;
mod submission;
mod tracking;
mod view;

use crate::{App, NetworkAction, Session};
use bododownload_engine::Engine;
use bododownload_lan::Host;
use serde::Serialize;
use slint::ComponentHandle;
use std::{
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::Mutex;

use commands::Request;
use discovery::current_reply;
#[cfg(any(target_os = "android", target_os = "ios"))]
pub use pairing::{opened, scanned};
#[cfg(all(target_os = "macos", feature = "mac-app-store"))]
pub(crate) use receiver::folder as receiving_folder;
use submission::Submission;
use tracking::Job;
use view::{check_device, show, DeviceInfo};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Which send has to stop. Only one runs at a time.
enum Stop {
    None,
    Any,
    To(String),
}

impl Stop {
    fn applies_to(&self, peer: &str) -> bool {
        match self {
            Self::None => false,
            Self::Any => true,
            Self::To(id) => id == peer,
        }
    }
}

struct Network {
    registry: Arc<devices::DeviceRegistry>,
    engine: Engine,
    downloads: PathBuf,
    receiver: Mutex<Option<Host>>,
    // Finds the address to listen on, given the one in use.
    address: fn(Option<Ipv4Addr>) -> Option<Ipv4Addr>,
    jobs: Mutex<Vec<Job>>,
    unresolved: Mutex<Option<Submission>>,
    stop_sending: tokio::sync::watch::Sender<Stop>,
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

pub fn connect(app: &App, engine: Engine, state: &Path, downloads: PathBuf) {
    let directory = state.join("lan");
    let jobs = tracking::load(&directory);
    let net = Arc::new(Network {
        registry: Arc::new(devices::DeviceRegistry::new(directory)),
        engine,
        downloads,
        receiver: Mutex::new(None),
        address: address::local,
        jobs: Mutex::new(jobs),
        unresolved: Mutex::new(None),
        stop_sending: tokio::sync::watch::Sender::new(Stop::None),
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
    let sending = net.clone();
    s.on_stop_sending(move || {
        sending.stop_sending.send_replace(Stop::Any);
    });
    let weak = app.as_weak();
    s.on_network(move |command, arg| {
        let Some(app) = weak.upgrade() else { return };
        let s = app.global::<Session>();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if command == NetworkAction::Folder {
            let net = net.clone();
            crate::platform::pick_folder(
                &app,
                &s.get_receive_folder(),
                move |app, dir| match dir {
                    Ok(Some(dir)) => submit(app, net, Request::Folder(dir)),
                    Ok(None) => (),
                    Err(error) => app
                        .global::<Session>()
                        .invoke_act(crate::ActionId::Notify, error.into()),
                },
            );
            return;
        }
        if let Some(request) = Request::capture(&s, command, arg.to_string()) {
            submit(&app, net.clone(), request);
        }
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

fn submit(app: &App, net: Arc<Network>, request: Request) {
    request.set_busy(&app.global::<Session>(), true);
    if matches!(request, Request::Handoff { .. }) {
        net.stop_sending.send_replace(Stop::None);
    }
    tokio::spawn(async move {
        let result = request.run(&net).await;
        let view = net.view().await;
        let mut check = Vec::new();
        if let Ok(view) = &view {
            check.extend(request.devices_to_check(view));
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
}

#[cfg(test)]
mod tests;

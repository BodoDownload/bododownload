//! Compose the device list, transfer destinations and remote progress rows.
use crate::{projection, Peer, Sent, Session};
use bododownload_lan::{Host, PairedDevice, PairedPeer};
use slint::{ComponentHandle, Model};
use std::{net::SocketAddrV4, path::PathBuf, sync::Arc};

use super::{current_reply, tracking::Job, Network, Result};

pub(super) struct DeviceInfo {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) local: Option<String>,
    pub(super) address: SocketAddrV4,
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

pub(super) struct View {
    pub(super) devices: Vec<DeviceInfo>,
    incoming: Vec<PairedPeer>,
    jobs: Vec<Job>,
    // The saved choice. The receiver only runs on a local network.
    receiving: bool,
    running: bool,
    problem: &'static str,
    folder: PathBuf,
}

impl View {
    pub(super) fn has_failed(&self, peer: &str) -> bool {
        self.jobs.iter().any(|job| job.failed_on(peer))
    }
}

impl Network {
    pub(super) async fn view(&self) -> Result<View> {
        let lock = self.receiver.lock().await;
        let incoming = match lock.as_ref() {
            Some(host) => host.peers()?,
            None => Host::saved_peers(&self.registry.directory().join("host"))?,
        };
        let config = self.config()?;
        Ok(View {
            devices: self.registry.list()?,
            incoming,
            jobs: self.jobs.lock().await.clone(),
            receiving: config.enabled,
            running: lock.is_some(),
            problem: self.receive_problem(&config, lock.as_ref()),
            folder: self.destination(&config),
        })
    }
}

fn phone(name: &str) -> bool {
    let name = name.to_lowercase();
    ["phone", "android", "ipad", "ios", "tablet"]
        .iter()
        .any(|s| name.contains(s))
}

pub(super) async fn check_device(net: Arc<Network>, id: String) {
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
    let answered = result.is_ok();
    let (available, problem) = match result {
        Ok(status) => (projection::units(status.available_bytes), ""),
        Err(bododownload_lan::LanError::Unauthorized) => {
            (String::new(), "Access revoked. Remove it and pair again.")
        }
        Err(_) => (String::new(), "Not reachable now"),
    };
    let peer = id.clone();
    let _ = net.ui.upgrade_in_event_loop(move |app| {
        let s = app.global::<Session>();
        apply_status(&s, &peer, address, &available, problem);
    });
    if answered && net.refresh_failed(&id).await.unwrap_or(false) {
        if let Ok(view) = net.view().await {
            let _ = net
                .ui
                .upgrade_in_event_loop(move |app| show(&app.global::<Session>(), view));
        }
    }
}

pub(super) fn apply_status(
    s: &Session,
    id: &str,
    address: SocketAddrV4,
    available: &str,
    problem: &str,
) {
    let mut peers: Vec<_> = s.get_peers().iter().collect();
    if let Some(peer) = peers.iter_mut().find(|p| p.outgoing && p.id == id) {
        peer.address = address.to_string().into();
        peer.available = available.into();
        peer.problem = problem.into();
        publish_peers(s, peers);
    }
}

// Outgoing rows are also the destinations in Download on and Continue on.
// Keep both models current even when an asynchronous status check finishes.
fn publish_peers(s: &Session, peers: Vec<Peer>) {
    crate::models::update(
        s.get_targets(),
        peers.iter().filter(|peer| peer.outgoing).cloned().collect(),
        |a, b| a.id == b.id,
        |m| s.set_targets(m),
    );
    crate::models::update(
        s.get_peers(),
        peers,
        |a, b| a.id == b.id,
        |m| s.set_peers(m),
    );
}

pub(super) fn show(
    s: &Session,
    View {
        devices,
        incoming,
        jobs,
        receiving,
        running,
        problem,
        folder,
    }: View,
) {
    let mut peers: Vec<Peer> = devices
        .iter()
        .map(|d| Peer {
            id: d.id.as_str().into(),
            name: d.name.as_str().into(),
            address: d.address.to_string().into(),
            outgoing: true,
            phone: phone(&d.name),
            mutual: running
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
                    if running {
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
    publish_peers(s, peers);
    s.set_receiving(receiving);
    s.set_receive_problem(problem.into());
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

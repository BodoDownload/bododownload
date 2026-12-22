//! Sent download history, persisted receipts and polling.
use crate::projection;
use bododownload_lan::{PairedDevice, RemoteDownload};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};

use super::{current_reply, save, Network, Result};

const SENT: &str = "sent.json";

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Job {
    peer: String,
    name: String,
    pub(super) last: RemoteDownload,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tracking_error: Option<TrackingError>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub(super) enum TrackingError {
    Removed,
    Revoked,
}

impl Job {
    pub(super) fn pending(&self) -> bool {
        use bododownload_engine::DownloadState::*;
        self.tracking_error.is_none() && !matches!(self.last.state, Completed | Failed | Canceled)
    }

    /// The other device can retry a failed download, so this row may still change.
    pub(super) fn failed_on(&self, peer: &str) -> bool {
        self.peer == peer
            && self.tracking_error.is_none()
            && self.last.state == bododownload_engine::DownloadState::Failed
    }

    pub(super) fn note(&self) -> String {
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

pub(super) fn load(directory: &Path) -> Vec<Job> {
    std::fs::read(directory.join(SENT))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

impl Network {
    fn save_jobs(&self, jobs: &[Job]) -> Result<()> {
        save(&self.registry.directory().join(SENT), &jobs)
    }

    pub(super) async fn forget_jobs(&self, peer: &str) -> Result<()> {
        let mut jobs = self.jobs.lock().await;
        jobs.retain(|j| j.peer != peer);
        self.save_jobs(&jobs)
    }

    pub(super) async fn hide(&self, id: &str) -> Result<()> {
        let mut jobs = self.jobs.lock().await;
        jobs.retain(|j| j.last.id != id);
        self.save_jobs(&jobs)
    }

    pub(super) async fn resume_tracking(&self, peer: &str) -> Result<()> {
        let mut jobs = self.jobs.lock().await;
        let mut changed = false;
        for job in jobs.iter_mut() {
            if job.peer == peer && matches!(job.tracking_error, Some(TrackingError::Revoked)) {
                job.tracking_error = None;
                changed = true;
            }
        }
        if changed {
            self.save_jobs(&jobs)?;
        }
        Ok(())
    }

    pub(super) async fn track(&self, peer: &str, name: String, last: RemoteDownload) -> Result<()> {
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
        self.save_jobs(&jobs)?;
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

    pub(super) async fn poll(&self) -> Result<()> {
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
        Ok(())
    }

    /// Ask about failed rows once their device answers. A row only changes when
    /// that download was retried there. True means the rows need an update.
    pub(super) async fn refresh_failed(&self, peer: &str) -> Result<bool> {
        let failed: Vec<_> = self
            .jobs
            .lock()
            .await
            .iter()
            .filter(|job| job.failed_on(peer))
            .map(|job| job.last.id.clone())
            .collect();
        let mut changed = false;
        for id in failed {
            let previous = self.registry.paired(peer).ok();
            match self.remote_status(peer, &id).await {
                Ok(download) if download.state != bododownload_engine::DownloadState::Failed => {
                    self.apply_poll(peer, &id, previous.as_ref(), Ok(download))
                        .await?;
                    changed = true;
                }
                Ok(_) | Err(bododownload_lan::LanError::Remote(_)) => {}
                Err(_) => break,
            }
        }
        Ok(changed)
    }

    pub(super) async fn apply_poll(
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
            .find(|j| j.last.id == id && (j.failed_on(peer) || j.peer == peer && j.pending()))
        {
            let pending = found.pending();
            match update {
                // A response belongs only to the job we requested. Never swap
                // a tracked row's identity for an unrelated receipt.
                Ok(download) if download.id != id => return Ok(()),
                Ok(download) => found.last = download,
                Err(issue) if pending => found.tracking_error = Some(issue),
                Err(_) => return Ok(()),
            }
            if !pending || !found.pending() {
                self.save_jobs(&jobs)?;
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

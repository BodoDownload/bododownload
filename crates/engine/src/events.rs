use crate::{native, Control, Download, DownloadState, Engine, Queue, Result};
use tokio::sync::{broadcast, watch};

/// The result of a single live transfer, with the queue state at the time it ended.
#[derive(Clone, Debug)]
pub struct TransferEnded {
    pub id: String,
    pub file_name: String,
    pub state: DownloadState,
    pub queue_idle: bool,
}

/// Transient UI state. Deadlines and hash counters belong to the current
/// process and must never be restored from the queue journal.
#[derive(Clone, Copy, Debug, Default)]
pub struct TransferActivity {
    pub pause_would_restart: bool,
    pub retry_in_seconds: Option<u64>,
    pub verified_bytes: Option<u64>,
    pub has_checksum: bool,
    pub can_handoff: bool,
    pub can_relocate: bool,
}

impl Queue {
    pub(super) fn pause_would_restart(&self, index: usize) -> bool {
        let r = &self.records()[index];
        r.download.state == DownloadState::Downloading
            && r.validator.is_none()
            && !r.ready_to_publish
            && self
                .running
                .get(&r.download.id)
                .is_some_and(|run| run.received > 0)
    }
}

impl Engine {
    pub fn transfer_activity(&self, id: &str) -> Result<TransferActivity> {
        let queue = self.queue();
        let index = queue.index(id)?;
        let r = &queue.records()[index];
        let state = r.download.state;
        let idle = !queue.running.contains_key(id) && !r.removal_pending;
        let retry_in_seconds = queue
            .recovery
            .get(id)
            .filter(|_| {
                state == DownloadState::Queued
                    && idle
                    && !queue.settings.queue_held
                    && queue.waiting_reason().is_none()
            })
            .map(|retry| {
                retry
                    .deadline
                    .saturating_duration_since(tokio::time::Instant::now())
                    .as_millis()
                    .div_ceil(1000) as u64
            })
            .filter(|seconds| *seconds > 0);
        let verified_bytes = queue
            .running
            .get(id)
            .filter(|_| state == DownloadState::Downloading)
            .and_then(|run| run.checking_digest.as_ref())
            .map(|count| count.load(std::sync::atomic::Ordering::Relaxed));
        Ok(TransferActivity {
            pause_would_restart: queue.pause_would_restart(index),
            retry_in_seconds,
            verified_bytes,
            has_checksum: r.expected_sha256.is_some() || !r.digests.is_empty(),
            can_handoff: idle
                && state == DownloadState::Paused
                && r.can_replace_source()
                && r.validator
                    .as_ref()
                    .is_some_and(|v| r.download.bytes_written < v.length),
            can_relocate: idle && r.can_relocate(),
        })
    }

    pub fn uses_background_for_link(&self, url: &str) -> bool {
        self.inner.native.get().is_some()
            && self.settings().allows_native_worker()
            && crate::parse_url(url).is_ok_and(|url| native::https_verbatim(url.as_str()))
    }

    /// Subscribe to live terminal events after a worker stops or finishes.
    pub fn transfer_events(&self) -> broadcast::Receiver<TransferEnded> {
        self.inner.transfer_events.subscribe()
    }

    /// Coalesced wakeups for automatic queue changes. Re-read the current
    /// snapshot on change, including when a retry starts after a long idle.
    pub fn recovery_notifications(&self) -> watch::Receiver<u64> {
        self.inner.recovery_notifications.subscribe()
    }

    pub(super) fn notify_recovery(&self) {
        self.inner.recovery_notifications.send_modify(|generation| {
            *generation = generation.wrapping_add(1);
        });
    }

    /// A full queue can contain years of history. For the tray, only snapshot live workers.
    pub fn active_transfers(&self) -> Vec<Download> {
        let queue = self.queue();
        let mut active: Vec<_> = queue
            .running
            .keys()
            .filter_map(|id| queue.index(id).ok())
            .filter(|&index| {
                matches!(
                    queue.records()[index].download.state,
                    DownloadState::Preparing
                        | DownloadState::Downloading
                        | DownloadState::Pausing
                        | DownloadState::Finalizing
                )
            })
            .collect();
        active.sort_unstable();
        active
            .into_iter()
            .map(|index| queue.snapshot(index))
            .collect()
    }

    pub fn has_running_transfers(&self) -> bool {
        !self.queue().running.is_empty()
    }

    /// Pause active transfers and interrupt link validation before exiting. A file whose
    /// publication already started may finish publishing.
    pub fn checkpoint_before_exit(&self) -> Result<Vec<String>> {
        self.checkpoint_workers(true)
    }

    /// Explicit user interruption also pauses newly claimed workers before
    /// their first network request. Reopening the queue must not restart them.
    pub fn pause_active(&self) -> Result<Vec<String>> {
        self.checkpoint_workers(false)
    }

    fn checkpoint_workers(&self, resume_on_open: bool) -> Result<Vec<String>> {
        let mut queue = self.queue();
        let pending: Vec<_> = queue.running.keys().cloned().collect();
        let mut checkpointed = Vec::with_capacity(pending.len());
        for id in pending {
            let index = queue.index(&id)?;
            let state = queue.records()[index].download.state;
            if matches!(
                state,
                DownloadState::Queued | DownloadState::Preparing | DownloadState::Downloading
            ) {
                self.update(&mut queue, index, |record| {
                    record.download.state = DownloadState::Pausing;
                    record.resume_on_open = resume_on_open;
                })?;
            }
            if !matches!(
                state,
                DownloadState::Canceled | DownloadState::Completed | DownloadState::Finalizing
            ) {
                queue.running[&id].control.request(Control::PAUSE);
            }
            if matches!(
                state,
                DownloadState::Queued
                    | DownloadState::Preparing
                    | DownloadState::Downloading
                    | DownloadState::Pausing
                    | DownloadState::Finalizing
            ) {
                checkpointed.push(id);
            }
        }
        Ok(checkpointed)
    }

    pub(super) fn notify_transfer_ended(&self, queue: &Queue, index: usize) {
        if self.inner.transfer_events.receiver_count() == 0 {
            return;
        }
        let download = &queue.records()[index].download;
        let queue_idle = queue.running.is_empty()
            && !queue
                .records()
                .iter()
                .any(|record| record.download.state == DownloadState::Queued);
        let _ = self.inner.transfer_events.send(TransferEnded {
            id: download.id.clone(),
            file_name: download.file_name.clone(),
            state: download.state,
            queue_idle,
        });
    }
}

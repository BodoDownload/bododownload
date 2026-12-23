//! User-initiated transitions and replacement of an expired link.

use crate::queue::Run;
use crate::remote::remote_remaining;
use crate::store::remove_stage;
use crate::{
    http, parse_url, Control, Download, DownloadState, Engine, Error, Result, StageReservation,
};
use std::path::Path;
use std::sync::atomic::Ordering;
use tokio::runtime::Handle;

impl Engine {
    /// Let downloads go on at the next launch when the system ends the process without
    /// warning, as Android does. Without this they wait for the user after a crash.
    pub fn recover_interrupted(&self) {
        self.inner.recover.store(true, Ordering::Relaxed);
    }

    pub fn pause(&self, id: &str) -> Result<Download> {
        self.pause_checked(id, true)
    }

    /// Recheck under the same queue lock as the stop request. A body may
    /// have started between the row snapshot and the user's click.
    pub fn pause_checked(&self, id: &str, discard_progress: bool) -> Result<Download> {
        let mut queue = self.queue();
        let index = queue.index(id)?;
        let state = queue.records()[index].download.state;
        if matches!(state, DownloadState::Paused | DownloadState::Pausing) {
            // A user pause can race a shutdown checkpoint. It must override
            // the automatic resume intent even after the worker has stopped.
            if queue.records()[index].resume_on_open {
                self.update(&mut queue, index, |record| record.resume_on_open = false)?;
            }
            return Ok(queue.snapshot(index));
        }
        if !matches!(
            state,
            DownloadState::Queued | DownloadState::Preparing | DownloadState::Downloading
        ) {
            return Err(Error::InvalidState(state));
        }
        if !discard_progress && queue.pause_would_restart(index) {
            return Err(Error::PauseWouldRestart);
        }
        let waiting = state == DownloadState::Queued && !queue.running.contains_key(id);
        self.update(&mut queue, index, |record| {
            record.download.state = if waiting {
                DownloadState::Paused
            } else {
                DownloadState::Pausing
            };
            record.queue_order = None;
            record.resume_on_open = false;
        })?;
        queue.recovery.remove(id);
        if let Some(run) = queue.running.get(id) {
            run.control.request(Control::PAUSE);
        } else {
            self.notify_transfer_ended(&queue, index);
        }
        Ok(queue.snapshot(index))
    }

    pub fn resume(&self, id: &str) -> Result<Download> {
        let runtime = Handle::try_current().map_err(|_| Error::RuntimeUnavailable)?;
        let download = {
            let mut queue = self.queue();
            let index = queue.index(id)?;
            let state = queue.records()[index].download.state;
            if queue.running.contains_key(id) {
                return Err(Error::StillStopping);
            }
            if !matches!(state, DownloadState::Paused | DownloadState::Failed) {
                return Err(Error::InvalidState(state));
            }
            let record = &queue.records()[index];
            if let Some(remote) = &record.remote {
                let directory = Path::new(&record.download.directory);
                let available =
                    self.remote_space(&queue, directory, remote.reserve_bytes, Some(id))?;
                let required = remote_remaining(record);
                if required > available {
                    return Err(Error::InsufficientSpace {
                        required,
                        available,
                    });
                }
            }
            let order = queue.next_queue_order();
            self.update(&mut queue, index, |record| record.requeue(order))?;
            queue.snapshot(index)
        };
        self.dispatch(&runtime);
        Ok(download)
    }

    /// Check a paused or failed row before offering a fresh link. This may
    /// inspect the partial file but never contacts the server. A row that is
    /// still pausing gets its answer early, without the file it is writing.
    pub fn can_replace_link(&self, id: &str) -> bool {
        let record = {
            let queue = self.queue();
            let Ok(index) = queue.index(id) else {
                return false;
            };
            let record = &queue.records()[index];
            if record.download.state == DownloadState::Pausing {
                return record.can_restart_source() || record.can_replace_source();
            }
            if queue.running.contains_key(id)
                || !matches!(
                    record.download.state,
                    DownloadState::Paused | DownloadState::Failed
                )
            {
                return false;
            }
            record.clone()
        };
        record.can_refresh_source()
    }

    /// Start a fresh source in place, verifying any saved ranges before reuse.
    pub async fn replace_link(&self, id: &str, url: &str) -> Result<Download> {
        let url = parse_url(url)?;
        let runtime = Handle::try_current().map_err(|_| Error::RuntimeUnavailable)?;
        let control = Control::new();
        let previous = {
            let mut queue = self.queue();
            let index = queue.index(id)?;
            if queue.running.contains_key(id) {
                return Err(Error::StillStopping);
            }
            let record = &queue.records()[index];
            if !matches!(
                record.download.state,
                DownloadState::Paused | DownloadState::Failed
            ) {
                return Err(Error::InvalidState(record.download.state));
            }
            if record.can_restart_source() {
                // A link can expire on the initial request. No saved bytes
                // means no comparison probe is needed. Use normal dispatch so
                // holds and transfer policies apply even to the first request.
                let order = queue.next_queue_order();
                self.update(&mut queue, index, |record| {
                    record.download.url = url.into();
                    record.download.total_bytes = None;
                    record.download.segments.clear();
                    record.validator = None;
                    record.sequential_source = None;
                    record.digests = Default::default();
                    record.requeue(order);
                })?;
                let download = queue.snapshot(index);
                drop(queue);
                self.dispatch(&runtime);
                return Ok(download);
            }
            if !record.can_replace_source() {
                return Err(Error::NoResumableProgress);
            }
            // Comparing the saved ranges can download all of them again.
            if let Some(reason) = queue.waiting_reason() {
                return Err(Error::Waiting(reason));
            }
            let previous = record.clone();
            // Reserve the same slot used by resume so the stage has no concurrent writers.
            let mut run = Run::for_verification(control.clone());
            run.uses_network = true;
            queue.running.insert(id.to_owned(), run);
            previous
        };
        let mut guard = StageReservation {
            engine: self.clone(),
            id: id.to_owned(),
            control: control.clone(),
            queued: false,
        };
        let (validator, digests) = http::verify_replacement(self, &url, &previous, &control.stop)
            .await
            .map_err(|error| match (&error, self.waiting_reason()) {
                (Error::Stopped, Some(reason)) => Error::Waiting(reason),
                _ => error,
            })?;
        let download = {
            let mut queue = self.queue();
            let index = queue.index(id)?;
            if control.stop.is_cancelled() {
                return Err(Error::Stopped);
            }
            let order = queue.next_queue_order();
            self.update(&mut queue, index, |record| {
                record.download.url = url.into();
                record.requeue(order);
                record.validator = Some(validator);
                record.sequential_source = None;
                record.digests = digests;
                record.preserve_on_resume = true;
            })?;
            queue.running.remove(id);
            queue.snapshot(index)
        };
        guard.queued = true;
        drop(guard);
        self.dispatch(&runtime);
        Ok(download)
    }

    pub fn cancel(&self, id: &str) -> Result<Download> {
        let mut queue = self.queue();
        let index = queue.index(id)?;
        let state = queue.records()[index].download.state;
        if matches!(state, DownloadState::Completed | DownloadState::Finalizing) {
            return Err(Error::InvalidState(state));
        }
        self.update(&mut queue, index, |record| {
            record.download.state = DownloadState::Canceled;
            record.resume_on_open = false;
            record.queue_order = None;
            record.download.error = None;
            record.download.error_code = None;
            record.download.speed_bps = 0;
            record.download.connections = 0;
        })?;
        queue.recovery.remove(id);
        if let Some(run) = queue.running.get(id) {
            run.control.request(Control::CANCEL);
        } else {
            remove_stage(&queue.records()[index])?;
            if state == DownloadState::Queued {
                self.notify_transfer_ended(&queue, index);
            }
        }
        Ok(queue.snapshot(index))
    }
}

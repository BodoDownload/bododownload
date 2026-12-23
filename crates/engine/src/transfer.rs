//! Run a scheduled transfer and reconcile its result with current queue state.

use crate::model::{segments_for, Record};
use crate::queue::Queue;
use crate::store::remove_stage;
use crate::{
    http, integrity, model, native, Body, Control, DownloadErrorCode, DownloadState, Engine, Error,
    Result,
};
use std::sync::atomic::Ordering;
use tokio::runtime::Handle;

impl Engine {
    pub(super) fn spawn(&self, runtime: &Handle, id: String, control: Control) {
        let engine = self.clone();
        runtime.spawn(async move {
            let result = engine.run(&id, &control).await;
            let returned_to_queue = engine.finish_run(&id, &control, result);
            engine.dispatch(&Handle::current());
            if returned_to_queue {
                engine.notify_recovery();
            }
        });
    }

    async fn run(&self, id: &str, control: &Control) -> Result<()> {
        let record = {
            let mut queue = self.queue();
            let index = queue.index(id)?;
            if control.stop.is_cancelled() {
                return Err(Error::Stopped);
            }
            self.update(&mut queue, index, |record| {
                record.download.state = DownloadState::Preparing;
                record.queue_order = None;
                // Saved up front, since a killed process gets no chance to do it. A pause clears it.
                record.resume_on_open = self.inner.recover.load(Ordering::Relaxed);
            })?;
            queue.records()[index].clone()
        };
        if record.stage_directory.is_none() {
            // The partial file lives in that folder too.
            self.restore_category(&record)?;
        }
        if record.ready_to_publish {
            return self.publish(id, control).await;
        }
        let native_lease = native::try_run(self, &record, control).await?;
        if native_lease.is_none() {
            http::run(self, &record, control).await?;
        }
        self.publish(id, control).await
    }

    pub(super) fn prepare_transfer(
        &self,
        id: &str,
        control: &Control,
        body: Body,
        length: Option<u64>,
        mut digests: integrity::Digests,
    ) -> Result<Record> {
        let mut queue = self.queue();
        let index = queue.index(id)?;
        if control.stop.is_cancelled() {
            return Err(Error::Stopped);
        }
        if let (Some(expected), Some(length)) = (queue.records()[index].expected_length, length) {
            if expected != length {
                return Err(Error::UnexpectedLength);
            }
        }
        let length = if queue.records()[index].remote.is_some() {
            length.or(queue.records()[index].expected_length)
        } else {
            length
        };
        let current = &queue.records()[index];
        let connections = current.connection_limit(queue.default_connections);
        let (validator, has_stage, sequential_source) = match body {
            Body::Native => (None, false, None),
            Body::Ranges {
                validator,
                has_stage,
            } => (Some(validator), has_stage, None),
            Body::Sequential(source) => (None, false, source),
        };
        let resume = has_stage
            && validator
                .as_ref()
                .zip(current.validator.as_ref())
                .is_some_and(|(next, previous)| next.same_entity(previous));
        // A failed range request can fall back to a full body. A retry can
        // also switch back to ranges. Only merge checksums for the same
        // final URL and strong ETag, independently of partial-file reuse.
        if !current.digests.is_empty() {
            let previous = model::ChecksumSource::key(
                current.validator.as_ref(),
                current.sequential_source.as_ref(),
            );
            let next = model::ChecksumSource::key(validator.as_ref(), sequential_source.as_ref());
            if resume || (previous.is_some() && previous == next) {
                digests.merge(&current.digests)?;
            }
        }
        if current.preserve_on_resume && !resume {
            return Err(Error::ReplacementMismatch);
        }
        if let Some(total) = length {
            let written = if resume {
                current.download.bytes_written
            } else {
                0
            };
            // Some drives reserve the whole file up front. Resuming keeps that space, and
            // starting over releases it.
            let saved = written.max(crate::store::allocated_stage(current));
            let required = total
                .saturating_sub(saved)
                .saturating_add(self.inner.store.publishing_copy(total));
            if current.remote.is_none() && current.stage_directory.is_none() {
                self.check_local_space(
                    &queue,
                    std::path::Path::new(&current.download.directory),
                    id,
                    required,
                )?;
            } else {
                self.inner.store.check_container_space(required)?;
            }
        }
        self.update(&mut queue, index, |record| {
            if !resume {
                record.download.segments = length.map_or_else(Vec::new, |length| {
                    segments_for(length, if validator.is_some() { connections } else { 1 })
                });
                record.download.bytes_written = 0;
            }
            record.download.total_bytes = length;
            record.download.connections = 0;
            record.download.state = DownloadState::Downloading;
            record.validator = validator;
            record.sequential_source = sequential_source.filter(|_| !digests.is_empty());
            record.digests = digests;
        })?;
        let record = queue.records()[index].clone();
        queue
            .running
            .get_mut(id)
            .expect("active run")
            .reset_progress(&record.download.segments);
        Ok(record)
    }

    /// A policy interruption or transient error can requeue the job without a terminal event.
    pub(super) fn finish_run(&self, id: &str, control: &Control, result: Result<()>) -> bool {
        let mut queue = self.queue();
        let index = queue.index(id).expect("active download exists");
        let run = queue.running.remove(id);
        let record = &queue.records()[index];
        // Interruptions hours apart must not add up to a failure. Only bytes that the next
        // attempt can keep count, or a server that always cuts off would be retried forever.
        if record.validator.is_some()
            && run
                .as_ref()
                .is_some_and(|run| run.gained >= crate::WORTHWHILE)
        {
            queue.recovery.remove(id);
        }
        let record = &queue.records()[index];
        let action = control.action();
        if record.download.state == DownloadState::Completed {
            queue.recovery.remove(id);
            self.notify_transfer_ended(&queue, index);
            return false;
        }
        if action == Control::CANCEL {
            self.clean_canceled_stage(&mut queue, index);
            self.notify_transfer_ended(&queue, index);
            return false;
        }
        let integrity_error = matches!(result, Err(Error::DigestMismatch | Error::InvalidDigest))
            .then_some(DownloadErrorCode::IntegrityFailure);
        // Without its file, a replaced link has no progress left to protect.
        let lost = matches!(result, Err(Error::InvalidStage))
            && std::fs::symlink_metadata(crate::store::stage_path(record))
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
        let invalidate = lost
            || matches!(result, Err(Error::DigestMismatch))
            || (!record.preserve_on_resume
                && matches!(
                    result,
                    Err(Error::InvalidRange
                        | Error::UnsupportedEncoding
                        | Error::InvalidStage
                        | Error::InvalidDigest)
                ));
        let error = result.err();
        // The policy can change again while a writer is checkpointing. Always
        // return deferred work to dispatch and let it check the current policy.
        let deferred = action == Control::DEFER
            && error.as_ref().is_some_and(|error| {
                matches!(error, Error::Stopped) || error.interrupted_network()
            });
        let retrying = action == 0
            && error
                .as_ref()
                .is_some_and(|error| self.retry_later(&mut queue, id, error));
        let order = if deferred {
            // Conditions stop every download at once. The ones that already started go on
            // first, or a nightly schedule would start new files and never finish any.
            Some(queue.deferred_order(id, run.map_or(0, |run| run.claim)))
        } else {
            retrying.then(|| queue.next_queue_order())
        };
        let persisted = self.update(&mut queue, index, |record| {
            record.download.connections = 0;
            record.download.error_code = None;
            record.queue_order = None;
            if invalidate {
                record.ready_to_publish = false;
                record.publication_identity = None;
                record.validator = None;
                record.digests = Default::default();
                record.sequential_source = None;
                record.preserve_on_resume = false;
            }
            if record.validator.is_none() && !record.ready_to_publish {
                record.download.bytes_written = 0;
                record.download.segments.clear();
            }
            if action != Control::PAUSE {
                record.resume_on_open = false;
            }
            if let Some(order) = order {
                record.download.state = DownloadState::Queued;
                record.queue_order = Some(order);
                record.download.error = None;
            } else if action == Control::PAUSE {
                record.download.state = DownloadState::Paused;
                record.download.error = error
                    .filter(|error| !matches!(error, Error::Stopped))
                    .map(|error| error.to_string());
            } else {
                record.download.state = DownloadState::Failed;
                record.download.error_code = integrity_error;
                if matches!(
                    error,
                    Some(
                        Error::HttpStatus(401 | 403 | 404 | 410)
                            | Error::RetryStatus(401 | 403 | 404 | 410, _)
                            | Error::ReplacementMismatch
                            | Error::DifferentFile
                    )
                ) && record.can_refresh_source()
                {
                    record.download.error_code = Some(DownloadErrorCode::LinkRefreshRequired);
                }
                record.download.error = error.map(|error| error.to_string());
            }
        });
        if let Err(error) = persisted {
            let record = queue.record_mut(index);
            record.queue_order = None;
            record.download.state = DownloadState::Failed;
            record.download.connections = 0;
            record.download.error = Some(error.to_string());
            record.download.error_code = integrity_error;
        }
        let record = &queue.records()[index];
        let requeued = record.download.state == DownloadState::Queued;
        // Non-resumable partials cannot be reused. Release their disk space
        // before the next dispatch performs a full-size admission check.
        if record.has_dead_stage()
            || (requeued && record.validator.is_none() && !record.ready_to_publish)
        {
            let _ = remove_stage(record);
        }
        if requeued {
            return true;
        }
        queue.recovery.remove(id);
        self.notify_transfer_ended(&queue, index);
        false
    }

    pub(super) fn clean_canceled_stage(&self, queue: &mut Queue, index: usize) {
        if let Err(error) = remove_stage(&queue.records()[index]) {
            queue.record_mut(index).download.error = Some(error.to_string());
            let _ = self.inner.store.save(queue.records());
        }
    }
}

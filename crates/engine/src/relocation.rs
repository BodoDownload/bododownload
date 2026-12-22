//! Move a stopped local transfer without exposing partial bytes under its final name.
use crate::store::{self, stage_path};
use crate::{
    admission, http, Control, DownloadState, Engine, Error, Queue, Result, Run, StageReservation,
};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

impl Engine {
    /// Count pending bytes of other active jobs on this volume only. A sparse
    /// stage's logical length includes holes, so credit only actual progress.
    pub(super) fn check_local_space(
        &self,
        queue: &Queue,
        directory: &Path,
        id: &str,
        required: u64,
    ) -> Result<()> {
        if required == 0 {
            return Ok(());
        }
        let mut available = self.remote_space(queue, directory, 0, Some(id))?;
        for (other, run) in &queue.running {
            if other == id {
                continue;
            }
            let Ok(index) = queue.index(other) else {
                continue;
            };
            let record = &queue.records()[index];
            let d = &record.download;
            if record.remote.is_none()
                && d.state == DownloadState::Downloading
                && crate::remote::shares_destination_space(directory, Path::new(&d.directory))
            {
                available = available.saturating_sub(
                    d.total_bytes
                        .unwrap_or_default()
                        .saturating_sub(run.received),
                );
            }
        }
        if required > available {
            return Err(Error::InsufficientSpace {
                required,
                available,
            });
        }
        Ok(())
    }

    /// Reserve the stage against concurrent resume, removal and handoff.
    /// All large I/O runs off the caller's thread, outside the queue lock.
    pub async fn relocate(&self, id: &str, directory: PathBuf) -> Result<()> {
        let engine = self.clone();
        let id = id.to_owned();
        tokio::task::spawn_blocking(move || engine.relocate_stopped(&id, &directory))
            .await
            .map_err(|_| Error::Worker)?
    }

    fn relocate_stopped(&self, id: &str, directory: &Path) -> Result<()> {
        let directory = directory
            .canonicalize()
            .map_err(|_| Error::InvalidDirectory)?;
        let label = directory.to_str().ok_or(Error::InvalidDirectory)?;
        if !directory.is_dir() {
            return Err(Error::InvalidDirectory);
        }
        let control = Control::new();
        let previous = {
            let mut queue = self.queue();
            let index = queue.index(id)?;
            let record = &queue.records()[index];
            if queue.running.contains_key(id) {
                return Err(Error::StillStopping);
            }
            if !record.can_relocate()
                || record.removal_pending
                || self.inner.store.private_stages.is_some()
            {
                return Err(Error::InvalidState(record.download.state));
            }
            if record.download.directory == label {
                return Ok(());
            }
            if !crate::valid_file_name(&record.download.file_name) {
                return Err(Error::InvalidFileName);
            }
            admission::available_name(
                &record.download.file_name,
                &directory,
                label,
                queue.records(),
                true,
            )?;
            self.check_local_space(
                &queue,
                &directory,
                id,
                record
                    .download
                    .total_bytes
                    .or(record.expected_length)
                    .unwrap_or(record.download.bytes_written),
            )?;
            let record = record.clone();
            queue
                .running
                .insert(id.into(), Run::for_verification(control.clone()));
            record
        };
        let _guard = StageReservation {
            engine: self.clone(),
            id: id.into(),
            control: control.clone(),
            queued: false,
        };
        let mut next = previous.clone();
        next.download.directory = label.into();
        let saved = previous.ready_to_publish
            || (previous.validator.is_some() && previous.download.bytes_written > 0);
        let old = store::trash_path(&previous);
        let target = stage_path(&next);
        let mut staged = None;
        if saved {
            let source = old.as_ref().map_err(|_| Error::InvalidStage)?;
            let mut input = store::open_regular_file(source)?;
            let metadata = input.metadata()?;
            http::validate_stage_file(&metadata)?;
            let identity = store::read_publication_identity(source)?;
            let mut tmp = tempfile::NamedTempFile::new_in(&directory)?;
            if previous.ready_to_publish {
                if identity.length != previous.download.bytes_written
                    || !previous
                        .publication_identity
                        .is_some_and(|expected| expected.matches(identity))
                {
                    return Err(Error::InvalidStage);
                }
                copy_extent(&mut input, tmp.as_file_mut(), 0, identity.length, &control)?;
            } else {
                if !http::has_reusable_stage(&previous) {
                    return Err(Error::InvalidStage);
                }
                #[cfg(windows)]
                store::set_sparse(tmp.as_file(), true);
                for segment in &previous.download.segments {
                    copy_extent(
                        &mut input,
                        tmp.as_file_mut(),
                        segment.start,
                        segment.written,
                        &control,
                    )?;
                }
            }
            tmp.as_file().sync_all()?;
            if !identity.matches(store::read_publication_identity(source)?) {
                return Err(Error::InvalidStage);
            }
            staged = Some((tmp.into_temp_path(), identity));
        }
        let mut queue = self.queue();
        let index = queue.index(id)?;
        if control.stop.is_cancelled() || queue.records()[index].removal_pending {
            return Err(Error::Stopped);
        }
        if directory.canonicalize()? != directory {
            return Err(Error::InvalidDirectory);
        }
        admission::available_name(
            &previous.download.file_name,
            &directory,
            label,
            queue.records(),
            true,
        )?;
        let old_identity = if let Some((tmp, identity)) = staged {
            tmp.persist_noclobber(&target).map_err(|e| e.error)?;
            Some(identity)
        } else {
            // A fresh transfer would otherwise truncate a pre-existing .part file.
            match std::fs::symlink_metadata(&target) {
                Ok(_) => return Err(Error::NameCollision),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                Err(error) => return Err(error.into()),
            }
            // A ranged download can have an empty stage before its first
            // checkpoint. Only remove a stage that still has this identity.
            old.as_ref()
                .ok()
                .filter(|_| previous.validator.is_some())
                .and_then(|source| store::read_publication_identity(source).ok())
        };
        let result = (|| {
            if saved {
                store::sync_directory(&directory)?;
            }
            let identity = if previous.ready_to_publish {
                Some(store::read_publication_identity(&target)?)
            } else {
                None
            };
            self.update(&mut queue, index, |record| {
                record.download.directory = label.into();
                record.publication_identity = identity;
            })
        })();
        drop(queue);
        if result.is_err() {
            if saved {
                let _ = std::fs::remove_file(target);
            }
            return result;
        }
        if let (Ok(old), Some(identity)) = (old, old_identity) {
            if store::read_publication_identity(&old).is_ok_and(|actual| identity.matches(actual)) {
                std::fs::remove_file(old)?;
            }
        }
        Ok(())
    }
}

fn copy_extent(
    input: &mut std::fs::File,
    output: &mut std::fs::File,
    offset: u64,
    mut remaining: u64,
    control: &Control,
) -> Result<()> {
    if remaining == 0 {
        return Ok(());
    }
    input.seek(SeekFrom::Start(offset))?;
    output.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0; 256 * 1024];
    while remaining > 0 {
        if control.stop.is_cancelled() {
            return Err(Error::Stopped);
        }
        let n = remaining.min(buf.len() as u64) as usize;
        input.read_exact(&mut buf[..n])?;
        output.write_all(&buf[..n])?;
        remaining -= n as u64;
    }
    Ok(())
}

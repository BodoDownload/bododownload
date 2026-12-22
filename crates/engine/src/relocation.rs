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
        let available = self.remote_space(queue, directory, 0, Some(id))?;
        let mut reserved = 0_u64;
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
                reserved = reserved.saturating_add(
                    d.total_bytes
                        .unwrap_or_default()
                        .saturating_sub(run.received.max(store::allocated_stage(record))),
                );
            }
        }
        store::require_space(directory, required, available, reserved)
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
                admission::Naming::Exact,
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
            // A fixed name lets the next move clear what a killed one left behind.
            let name = format!(".bododownload-{id}.moving");
            match std::fs::remove_file(directory.join(&name)) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(error.into())
                }
                _ => (),
            }
            if previous.ready_to_publish {
                if identity.length != previous.download.bytes_written
                    || !previous
                        .publication_identity
                        .is_some_and(|expected| expected.matches(identity))
                {
                    return Err(Error::InvalidStage);
                }
            } else if !http::has_reusable_stage(&previous) {
                return Err(Error::InvalidStage);
            }
            // Many drives can share the bytes with a file in another of their folders.
            let path = directory.join(&name);
            let tmp = if store::clone_file(source, &path).is_ok() {
                tempfile::TempPath::try_from_path(path)?
            } else {
                let written = previous.download.bytes_written;
                let total = previous
                    .download
                    .total_bytes
                    .or(previous.expected_length)
                    .unwrap_or(written);
                // On the same drive, the old copy makes room for the rest of the file.
                let same = crate::remote::shares_destination_space(
                    &directory,
                    Path::new(&previous.download.directory),
                );
                let required = if same {
                    written.max(total.saturating_sub(written))
                } else {
                    total
                };
                self.check_local_space(&self.queue(), &directory, id, required)?;
                let mut tmp = tempfile::Builder::new()
                    .prefix(&name)
                    .rand_bytes(0)
                    .tempfile_in(&directory)?;
                if previous.ready_to_publish {
                    copy_extent(&mut input, tmp.as_file_mut(), 0, identity.length, &control)?;
                } else {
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
                tmp.into_temp_path()
            };
            if !identity.matches(store::read_publication_identity(source)?) {
                return Err(Error::InvalidStage);
            }
            staged = Some((tmp, identity));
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
            admission::Naming::Exact,
        )?;
        let old_identity = if let Some((tmp, identity)) = staged {
            store::publish_new(&tmp, &target)?;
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
                // The download already uses the new folder, so this must not report a failure.
                let _ = store::remove_file_soon(&old);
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

//! Publish a verified file and resolve only its committed identity for readers.

#[cfg(target_os = "android")]
use crate::store::rename_no_replace;
use crate::store::{
    final_path, read_publication_identity, remove_stage, stage_is_published, stage_path,
    sync_directory_async,
};
use crate::{folders, store, Control, DownloadState, Engine, Error, Result};
use std::io;
use std::path::{Path, PathBuf};

impl Engine {
    /// Resolve only a completed local file, never a stage, link, or replacement.
    pub fn completed_file(&self, id: &str) -> Result<PathBuf> {
        let record = {
            let queue = self.queue();
            queue.records()[queue.index(id)?].clone()
        };
        if record.download.state != DownloadState::Completed {
            return Err(Error::InvalidState(record.download.state));
        }
        let path = store::trash_path(&record)?;
        let actual = read_publication_identity(&path)?;
        if record
            .publication_identity
            .is_some_and(|expected| !expected.matches(actual))
        {
            return Err(Error::InvalidStage);
        }
        Ok(path)
    }

    /// Open a read-only handle for local consumers such as a paired-device
    /// checksum search. Published content may have no accessible filesystem path.
    pub fn open_completed(&self, id: &str) -> Result<std::fs::File> {
        if let Some(provider) = &self.inner.store.publisher {
            let queue = self.queue();
            let record = &queue.records()[queue.index(id)?];
            if record.download.state != DownloadState::Completed {
                return Err(Error::InvalidState(record.download.state));
            }
            if record.stage_directory.is_some() {
                drop(queue);
                return Ok(provider.open(id)?);
            }
        }
        Ok(store::open_regular_file(&self.completed_file(id)?)?)
    }

    /// Recreate an automatic category folder that was deleted while a download waited.
    /// Let the app tell the system that a finished file came from the internet, before it
    /// gets its name. Command-line downloads stay unmarked, as with other such tools.
    pub fn mark_finished_files(&self, mark: fn(&Path)) {
        let _ = self.inner.mark.set(mark);
    }

    pub(super) fn restore_category(&self, record: &crate::model::Record) -> Result<()> {
        if let Some(root) = &self.inner.store.organized {
            let dir = Path::new(&record.download.directory);
            if dir.parent() == Some(root) {
                if let Some(folder) = dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| folders::valid_folder(s))
                {
                    folders::child(root, folder)?;
                }
            }
        }
        Ok(())
    }

    pub(super) async fn publish(&self, id: &str, control: &Control) -> Result<()> {
        let (publication_identity, check) = {
            let mut queue = self.queue();
            if control.stop.is_cancelled() {
                return Err(Error::Stopped);
            }
            let record = &queue.records()[queue.index(id)?];
            let identity = match record.publication_identity {
                Some(identity) => identity,
                None => {
                    read_publication_identity(&stage_path(record)).map_err(invalid_missing_stage)?
                }
            };
            let expected_length = if record.ready_to_publish {
                record.download.bytes_written
            } else {
                queue.running.get(id).expect("active run").received
            };
            if identity.length != expected_length {
                return Err(Error::InvalidStage);
            }
            if record
                .expected_length
                .is_some_and(|size| size != expected_length)
            {
                return Err(Error::UnexpectedLength);
            }
            let mut digests = record.digests.clone();
            if let Some(expected) = &record.expected_sha256 {
                digests.require_sha256(expected)?;
            }
            let check = (!digests.is_empty()).then(|| {
                (
                    digests,
                    stage_path(record),
                    std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
                )
            });
            if let Some((_, _, progress)) = &check {
                // Network work is complete. A route change during a large
                // local hash must not discard a whole sequential download.
                queue
                    .running
                    .get_mut(id)
                    .expect("active run")
                    .checking_digest = Some(progress.clone());
            }
            (identity, check)
        };
        if let Some((digests, stage, progress)) = check {
            digests
                .verify(stage, control.stop.clone(), progress)
                .await?;
        }
        let record = {
            let mut queue = self.queue();
            let index = queue.index(id)?;
            if control.stop.is_cancelled() {
                return Err(Error::Stopped);
            }
            let received = queue.running.get(id).expect("active run").received;
            self.update(&mut queue, index, |record| {
                if !record.ready_to_publish {
                    record.download.bytes_written = received;
                    record.download.total_bytes.get_or_insert(received);
                    for segment in &mut record.download.segments {
                        segment.written = segment.end - segment.start;
                    }
                }
                record.ready_to_publish = true;
                record.download.state = DownloadState::Finalizing;
                record.download.connections = 0;
                record.publication_identity = Some(publication_identity);
            })?;
            queue.records()[index].clone()
        };
        let stage = stage_path(&record);
        let output = final_path(&record);
        // Check the category again before making a file visible. Its folder
        // may have moved or been replaced while the transfer was running.
        self.restore_category(&record)?;
        // A relocated mobile container recreates its category above. Validate
        // the resulting path only once that directory is available.
        let mut identity = publication_identity;
        let published_name = if let Some(provider) = self.inner.store.publisher.clone() {
            let download = record.download.clone();
            let name = tokio::task::spawn_blocking(move || {
                let actual = read_publication_identity(&stage).map_err(invalid_missing_stage)?;
                if !publication_identity.matches(actual) {
                    return Err(Error::InvalidStage);
                }
                let name = provider.publish(&download, &stage)?;
                // The provider numbers names itself, and the file is already visible.
                if name.len() > 255 || name.contains(['/', '\0']) || [".", ".."].contains(&&*name) {
                    return Err(Error::InvalidFileName);
                }
                Ok(name)
            })
            .await
            .map_err(|_| Error::Worker)??;
            Some(name)
        } else {
            #[cfg(not(target_os = "android"))]
            let mark = self.inner.mark.get().copied();
            store::check_directory(&output).await?;
            let already_published = stage_is_published(&record);
            if !already_published {
                #[cfg(target_os = "android")]
                {
                    identity = tokio::task::spawn_blocking(move || {
                        let actual =
                            read_publication_identity(&stage).map_err(invalid_missing_stage)?;
                        if !publication_identity.matches(actual) {
                            return Err(Error::InvalidStage);
                        }
                        rename_no_replace(&stage, &output).map_err(publish_error)?;
                        Ok(publication_identity)
                    })
                    .await
                    .map_err(|_| Error::Worker)??;
                }
                #[cfg(not(target_os = "android"))]
                {
                    if !tokio::fs::symlink_metadata(&stage)
                        .await
                        .is_ok_and(|metadata| {
                            metadata.file_type().is_file()
                                && metadata.len() == record.download.bytes_written
                        })
                    {
                        return Err(Error::InvalidStage);
                    }
                    identity = tokio::task::spawn_blocking(move || {
                        // Check first, so that a replaced stage never becomes visible.
                        let actual =
                            read_publication_identity(&stage).map_err(invalid_missing_stage)?;
                        if !publication_identity.matches(actual) {
                            return Err(Error::InvalidStage);
                        }
                        store::share_finished(&stage);
                        if let Some(mark) = mark {
                            mark(&stage);
                        }
                        let moved = store::publish_new(&stage, &output).map_err(publish_error)?;
                        let actual =
                            read_publication_identity(&output).map_err(invalid_missing_stage)?;
                        // FAT can number a file by its folder entry, which a move changes.
                        if !moved && !publication_identity.matches(actual) {
                            return Err(Error::InvalidStage);
                        }
                        Ok(actual)
                    })
                    .await
                    .map_err(|_| Error::Worker)??;
                }
            }
            sync_directory_async(PathBuf::from(&record.download.directory)).await?;
            None
        };
        {
            let mut queue = self.queue();
            let index = queue.index(id)?;
            self.update(&mut queue, index, |record| {
                if let Some(name) = published_name {
                    record.download.file_name = name;
                }
                record.publication_identity = Some(identity);
                record.resume_on_open = false;
                record.sequential_source = None;
                record.download.mark_completed();
            })?;
        }
        let _ = remove_stage(&record);
        Ok(())
    }
}

fn publish_error(error: io::Error) -> Error {
    if error.kind() == io::ErrorKind::AlreadyExists {
        Error::NameCollision
    } else {
        Error::Publish(error)
    }
}

fn invalid_missing_stage(error: Error) -> Error {
    match error {
        Error::Io(error) if error.kind() == io::ErrorKind::NotFound => Error::InvalidStage,
        other => other,
    }
}

use crate::queue::Queue;
use crate::store::{read_publication_identity, trash_path};
use crate::{DownloadState, Engine, Error, Result};
use std::path::Path;

impl Engine {
    /// Remove an idle download from the queue and keep its finished file in place.
    pub fn remove(&self, id: &str) -> Result<()> {
        let mut queue = self.queue();
        let index = removable_index(&queue, id)?;
        let record = queue.records()[index].clone();
        queue.remove(&self.inner.store, index)?;
        // Nothing can find or resume an unfinished file without its record. Keep one that
        // has all its bytes unless it is in private storage, where nobody could reach it.
        if record.download.state != DownloadState::Completed
            && (record.stage_directory.is_some() || !record.ready_to_publish)
        {
            let _ = crate::store::remove_stage(&record);
        }
        Ok(())
    }

    /// Move the managed file to the native Trash before removing the idle download.
    pub fn trash(&self, id: &str, move_to_trash: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
        let (path, identity) = {
            let mut queue = self.queue();
            let index = removable_index(&queue, id)?;
            let record = &queue.records()[index];
            let path = trash_path(record)?;
            let identity = match read_publication_identity(&path) {
                Ok(identity) => identity,
                Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                    return queue.remove(&self.inner.store, index);
                }
                Err(Error::InvalidStage) => return Err(Error::UnverifiedTrashFile),
                Err(error) => return Err(error),
            };
            if record.download.state == DownloadState::Completed
                && !record
                    .publication_identity
                    .is_some_and(|expected| expected.matches(identity))
            {
                return Err(Error::UnverifiedTrashFile);
            }
            self.update(&mut queue, index, |record| record.removal_pending = true)?;
            (path, identity)
        };

        let moved = match read_publication_identity(&path) {
            Ok(actual) if actual == identity => move_to_trash(&path),
            _ => Err(Error::UnverifiedTrashFile),
        };
        let mut queue = self.queue();
        let index = queue.pending_removal_index(id);
        let result = match moved {
            Ok(()) => queue.remove(&self.inner.store, index),
            Err(error) => {
                queue.record_mut(index).removal_pending = false;
                self.inner.store.save(queue.records())?;
                Err(error)
            }
        };
        if result.is_err() {
            // A failed journal write must allow an immediate retry. The persisted intent
            // still lets a restarted process reconcile the original path.
            queue.record_mut(index).removal_pending = false;
        }
        result
    }
}

fn removable_index(queue: &Queue, id: &str) -> Result<usize> {
    let index = queue.index(id)?;
    let state = queue.records()[index].download.state;
    if !matches!(
        state,
        DownloadState::Paused
            | DownloadState::Failed
            | DownloadState::Canceled
            | DownloadState::Completed
    ) {
        return Err(Error::InvalidState(state));
    }
    if queue.running.contains_key(id) {
        return Err(Error::StillStopping);
    }
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Record;
    use crate::queue::{Control, Run};
    use crate::store::{final_path, stage_path, Store};
    use crate::Download;
    use std::fs;
    use uuid::Uuid;

    fn record(directory: &Path, state: DownloadState, name: &str) -> Record {
        Record {
            download: Download {
                id: Uuid::new_v4().to_string(),
                url: "https://example.com/file".into(),
                file_name: name.into(),
                directory: directory.canonicalize().unwrap().to_str().unwrap().into(),
                state,
                bytes_written: 0,
                total_bytes: None,
                speed_bps: 0,
                connections: 0,
                error: None,
                error_code: None,
                added_at_ms: None,
                completed_at_ms: None,
                segments: vec![],
            },
            batch: None,
            queue_order: None,
            requested_connections: 1,
            connection_override: None,
            expected_length: None,
            captured: false,
            expected_sha256: None,
            remote: None,
            validator: None,
            digests: Default::default(),
            sequential_source: None,
            preserve_on_resume: false,
            stage_directory: None,
            ready_to_publish: false,
            publication_identity: None,
            removal_pending: false,
            resume_on_open: false,
        }
    }

    fn open(directory: &Path, records: &[Record]) -> Engine {
        let (store, _) = Store::open(directory.into()).unwrap();
        store.save(records).unwrap();
        drop(store);
        Engine::open(directory.into()).unwrap()
    }

    #[test]
    fn list_removal_keeps_files_and_persists_other_records() {
        let scratch = tempfile::tempdir().unwrap();
        let state = scratch.path().join("state");
        let removed = record(scratch.path(), DownloadState::Completed, "kept.bin");
        let other = record(scratch.path(), DownloadState::Paused, "other.bin");
        let path = final_path(&removed);
        fs::write(&path, b"kept file").unwrap();
        let engine = open(&state, &[removed.clone(), other.clone()]);
        engine.remove(&removed.download.id).unwrap();
        assert_eq!(
            engine.download(&other.download.id).unwrap().file_name,
            "other.bin"
        );
        assert_eq!(fs::read(path).unwrap(), b"kept file");
        drop(engine);
        let engine = Engine::open(state).unwrap();
        assert_eq!(engine.list().len(), 1);
        assert_eq!(engine.list()[0].id, other.download.id);
    }

    #[test]
    fn removal_deletes_a_partial_that_nothing_could_resume() {
        let scratch = tempfile::tempdir().unwrap();
        let state = scratch.path().join("state");
        let mut partial = record(scratch.path(), DownloadState::Paused, "partial.bin");
        partial.validator = Some(crate::model::Validator {
            resource: partial.download.url.clone(),
            etag: "\"v1\"".into(),
            length: 12,
        });
        // Every byte arrived, but the file could not get its final name yet.
        let mut whole = record(scratch.path(), DownloadState::Failed, "whole.bin");
        whole.ready_to_publish = true;
        for item in [&partial, &whole] {
            fs::write(stage_path(item), b"saved bytes").unwrap();
        }
        let engine = open(&state, &[partial.clone(), whole.clone()]);
        engine.remove(&partial.download.id).unwrap();
        engine.remove(&whole.download.id).unwrap();
        assert!(engine.list().is_empty());
        assert!(!stage_path(&partial).exists());
        assert_eq!(fs::read(stage_path(&whole)).unwrap(), b"saved bytes");
    }

    #[test]
    fn trash_failure_keeps_the_row_and_success_removes_the_file_and_row() {
        let scratch = tempfile::tempdir().unwrap();
        let state = scratch.path().join("state");
        let mut completed = record(scratch.path(), DownloadState::Completed, "managed.bin");
        let path = final_path(&completed);
        fs::write(&path, b"managed file").unwrap();
        completed.publication_identity = Some(read_publication_identity(&path).unwrap());
        let id = &completed.download.id;
        let engine = open(&state, &[completed.clone()]);
        let error = engine.trash(id, |_| Err(Error::Trash("test failure".into())));
        assert!(matches!(error, Err(Error::Trash(_))));
        assert!(engine.download(id).is_ok());
        assert_eq!(fs::read(&path).unwrap(), b"managed file");
        let recycled = scratch.path().join("fake-trash");
        engine
            .trash(id, |source| {
                assert!(matches!(engine.remove(id), Err(Error::Removing)));
                fs::rename(source, &recycled)?;
                Ok(())
            })
            .unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read(recycled).unwrap(), b"managed file");
        drop(engine);
        assert!(Engine::open(state).unwrap().list().is_empty());
    }

    #[test]
    fn refuses_legacy_and_replaced_files_at_the_original_path() {
        let scratch = tempfile::tempdir().unwrap();
        let state = scratch.path().join("state");
        let mut completed = record(scratch.path(), DownloadState::Completed, "managed.bin");
        let path = final_path(&completed);
        fs::write(&path, b"original").unwrap();
        let engine = open(&state, &[completed.clone()]);
        assert!(matches!(
            engine.trash(&completed.download.id, |_| panic!(
                "called Trash without an identity"
            )),
            Err(Error::UnverifiedTrashFile)
        ));
        drop(engine);
        completed.publication_identity = Some(read_publication_identity(&path).unwrap());
        fs::rename(&path, scratch.path().join("original.bin")).unwrap();
        fs::write(&path, b"new file").unwrap();
        let engine = open(&state, &[completed.clone()]);
        assert!(matches!(
            engine.trash(&completed.download.id, |_| panic!(
                "called Trash on another file"
            )),
            Err(Error::UnverifiedTrashFile)
        ));
        assert!(engine.download(&completed.download.id).is_ok());
        assert_eq!(fs::read(path).unwrap(), b"new file");
    }

    #[test]
    fn trash_checks_idle_state_and_only_moves_a_paused_partial() {
        let scratch = tempfile::tempdir().unwrap();
        let state = scratch.path().join("state");
        let paused = record(scratch.path(), DownloadState::Paused, "other.bin");
        let id = &paused.download.id;
        let path = stage_path(&paused);
        let other_file = final_path(&paused);
        fs::write(&path, b"partial").unwrap();
        fs::write(&other_file, b"another file").unwrap();
        let engine = open(&state, &[paused.clone()]);
        engine
            .queue()
            .running
            .insert(id.clone(), Run::new(Control::new()));
        assert!(matches!(engine.remove(id), Err(Error::StillStopping)));
        engine.queue().running.remove(id);
        {
            let mut queue = engine.queue();
            let index = queue.index(id).unwrap();
            queue.record_mut(index).download.state = DownloadState::Queued;
        }
        assert!(matches!(
            engine.remove(id),
            Err(Error::InvalidState(DownloadState::Queued))
        ));
        {
            let mut queue = engine.queue();
            let index = queue.index(id).unwrap();
            queue.record_mut(index).download.state = DownloadState::Paused;
        }
        engine
            .trash(id, |source| {
                assert_eq!(source, path);
                fs::rename(source, scratch.path().join("fake-trash"))?;
                Ok(())
            })
            .unwrap();
        assert_eq!(fs::read(other_file).unwrap(), b"another file");
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_symbolic_link_instead_of_a_partial_file() {
        use std::os::unix::fs::symlink;

        let scratch = tempfile::tempdir().unwrap();
        let state = scratch.path().join("state");
        let mut paused = record(scratch.path(), DownloadState::Paused, "other.bin");
        // A resumable partial: startup keeps it, so only Trash can meet the symlink.
        paused.validator = Some(crate::model::Validator {
            resource: paused.download.url.clone(),
            etag: "\"v1\"".into(),
            length: 4,
        });
        let output = final_path(&paused);
        fs::write(&output, b"keep").unwrap();
        symlink(&output, stage_path(&paused)).unwrap();
        let engine = open(&state, &[paused.clone()]);
        assert!(matches!(
            engine.trash(&paused.download.id, |_| panic!("called Trash on a symlink")),
            Err(Error::UnverifiedTrashFile)
        ));
        assert_eq!(fs::read(output).unwrap(), b"keep");
    }

    #[test]
    fn restart_completes_a_removal_only_after_the_file_is_gone() {
        let scratch = tempfile::tempdir().unwrap();
        let state = scratch.path().join("state");
        let mut moved = record(scratch.path(), DownloadState::Failed, "moved.bin");
        let mut kept = record(scratch.path(), DownloadState::Paused, "kept.bin");
        moved.removal_pending = true;
        kept.removal_pending = true;
        kept.validator = Some(crate::model::Validator {
            resource: kept.download.url.clone(),
            etag: "\"v1\"".into(),
            length: 12,
        });
        fs::write(stage_path(&kept), b"kept partial").unwrap();
        let engine = open(&state, &[moved.clone(), kept.clone()]);
        assert!(matches!(
            engine.download(&moved.download.id),
            Err(Error::NotFound)
        ));
        assert!(engine.download(&kept.download.id).is_ok());
        assert_eq!(fs::read(stage_path(&kept)).unwrap(), b"kept partial");
    }
}

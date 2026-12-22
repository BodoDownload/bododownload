//! Peer ownership and disk reservations shared by remote admission and running transfers.

use crate::model::Record;
use crate::queue::Queue;
use crate::store::stage_path;
use crate::{Download, DownloadState, Engine, Error, Result};
use std::path::Path;

impl Engine {
    pub fn remote_download(&self, id: &str, peer_id: &str) -> Result<Download> {
        let queue = self.queue();
        let index = queue.index(id)?;
        match &queue.records()[index].remote {
            Some(remote) if remote.peer_id == peer_id => Ok(queue.snapshot(index)),
            _ => Err(Error::NotFound),
        }
    }

    pub fn available_remote_space(&self, directory: &Path, reserve_bytes: u64) -> Result<u64> {
        let directory = directory
            .canonicalize()
            .map_err(|_| Error::InvalidDirectory)?;
        if !directory.is_dir() {
            return Err(Error::InvalidDirectory);
        }
        self.remote_space(&self.queue(), &directory, reserve_bytes, None)
    }

    pub(super) fn remote_space(
        &self,
        queue: &Queue,
        directory: &Path,
        reserve_bytes: u64,
        exclude_id: Option<&str>,
    ) -> Result<u64> {
        let _guard = self
            .inner
            .remote_writes
            .lock()
            .expect("remote disk budget poisoned");
        let space = fs2::statvfs(directory)?;
        let block = space.allocation_granularity().max(1);
        let mut available = space.available_space().saturating_sub(reserve_bytes);
        for record in queue.records() {
            if record.remote.is_some()
                && Some(record.download.id.as_str()) != exclude_id
                && matches!(
                    record.download.state,
                    DownloadState::Queued
                        | DownloadState::Preparing
                        | DownloadState::Downloading
                        | DownloadState::Pausing
                        | DownloadState::Paused
                        | DownloadState::Finalizing
                )
                && shares_destination_space(directory, Path::new(&record.download.directory))
            {
                let reserved = remote_remaining(record)
                    .div_ceil(block)
                    .saturating_mul(block);
                available = available.saturating_sub(reserved);
            }
        }
        Ok(available - available % block)
    }

    pub(super) fn write_remote<T>(
        &self,
        stage: &Path,
        reserve_bytes: u64,
        required: u64,
        write: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let _guard = self
            .inner
            .remote_writes
            .lock()
            .expect("remote disk budget poisoned");
        let directory = stage.parent().ok_or(Error::InvalidDirectory)?;
        let available = fs2::available_space(directory)?.saturating_sub(reserve_bytes);
        if required > available {
            return Err(Error::InsufficientSpace {
                required,
                available,
            });
        }
        write()
    }
}

pub(super) fn remote_remaining(record: &Record) -> u64 {
    let credited = if record.download.bytes_written == 0 {
        0
    } else {
        let stage = stage_path(record);
        std::fs::symlink_metadata(&stage)
            .ok()
            .filter(|metadata| metadata.is_file())
            .and_then(|_| std::fs::File::open(stage).ok())
            .and_then(|file| fs2::FileExt::allocated_size(&file).ok())
            .unwrap_or(0)
            .min(record.download.bytes_written)
    };
    record.expected_length.unwrap_or(0).saturating_sub(credited)
}

pub(super) fn shares_destination_space(directory: &Path, other: &Path) -> bool {
    if directory == other {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let device = |path: &Path| std::fs::metadata(path).ok().map(|entry| entry.dev());
        device(directory)
            .zip(device(other))
            .is_some_and(|(a, b)| a == b)
    }
    #[cfg(windows)]
    {
        directory.components().next() == other.components().next()
    }
    #[cfg(not(any(unix, windows)))]
    false
}

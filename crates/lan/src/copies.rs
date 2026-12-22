use crate::{Client, CopyQuery, KnownCopy, LanError};
use bododownload_engine::{CompletedCandidate, Engine, Error as EngineError};
use ring::digest::{Context as Sha256, SHA256};
use serde::Serialize;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
#[cfg(feature = "host")]
use std::time::SystemTime;
use tokio::fs::File;
#[cfg(feature = "host")]
use tokio::io::AsyncSeekExt;
use tokio::io::AsyncWriteExt;

const HASH_BUFFER_BYTES: usize = 256 * 1024;
pub(crate) const COPY_BUFFER_BYTES: usize = 256 * 1024;
const MAX_MATCHING_SIZE_CANDIDATES: usize = 16;

pub(crate) struct CopyMatch {
    pub(crate) info: KnownCopy,
    #[cfg(feature = "host")]
    file: File,
    #[cfg(feature = "host")]
    modified: SystemTime,
}

#[cfg(feature = "host")]
impl CopyMatch {
    pub(crate) async fn take_file(mut self) -> Result<File, LanError> {
        let metadata = self.file.metadata().await?;
        if metadata.len() != self.info.size_bytes || metadata.modified()? != self.modified {
            return Err(LanError::CopyMismatch);
        }
        self.file.rewind().await?;
        Ok(self.file)
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedCopy {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub sha256: String,
}

pub async fn find_local_copy(
    engine: &Engine,
    query: CopyQuery,
) -> Result<Option<KnownCopy>, LanError> {
    Ok(find(engine, query).await?.map(|matched| matched.info))
}

pub(crate) async fn find(engine: &Engine, query: CopyQuery) -> Result<Option<CopyMatch>, LanError> {
    let expected = verified_digest(&query.sha256)?;
    let candidates = engine.completed_candidates(query.size_bytes, MAX_MATCHING_SIZE_CANDIDATES);
    if candidates.is_empty() {
        return Ok(None);
    }
    let stopped = Arc::new(AtomicBool::new(false));
    let _cancel = CancelLookup(stopped.clone());
    let engine = engine.clone();
    // Read and hash in one worker. A dropped lookup stops it between reads.
    tokio::task::spawn_blocking(move || {
        find_in_history(&engine, candidates, query.size_bytes, expected, &stopped)
    })
    .await
    .map_err(|_| LanError::Unavailable)?
}

struct CancelLookup(Arc<AtomicBool>);

impl Drop for CancelLookup {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn find_in_history(
    engine: &Engine,
    candidates: Vec<CompletedCandidate>,
    size_bytes: u64,
    expected: String,
    stopped: &AtomicBool,
) -> Result<Option<CopyMatch>, LanError> {
    let mut buffer = vec![0; HASH_BUFFER_BYTES];
    for download in candidates {
        if stopped.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let Ok(mut file) = engine.open_completed(&download.id) else {
            continue;
        };
        let before = file.metadata()?;
        if before.len() != size_bytes {
            continue;
        }
        let modified = before.modified()?;
        let mut digest = Sha256::new(&SHA256);
        let mut remaining = size_bytes;
        while remaining > 0 {
            if stopped.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let size = buffer.len().min(remaining.try_into().unwrap_or(usize::MAX));
            let read = match file.read(&mut buffer[..size]) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
            remaining -= read as u64;
        }
        let after = file.metadata()?;
        if remaining == 0
            && after.len() == size_bytes
            && after.modified()? == modified
            && digest_hex(digest) == expected
        {
            return Ok(Some(CopyMatch {
                info: KnownCopy {
                    id: download.id,
                    file_name: download.file_name,
                    sha256: expected,
                    size_bytes,
                },
                #[cfg(feature = "host")]
                file: File::from_std(file),
                #[cfg(feature = "host")]
                modified,
            }));
        }
    }
    Ok(None)
}

pub async fn save_peer_copy(
    client: &Client,
    copy: KnownCopy,
    directory: &Path,
    reserve_bytes: u64,
) -> Result<SavedCopy, LanError> {
    if !bododownload_engine::valid_file_name(&copy.file_name) {
        return Err(LanError::InvalidInput(
            "The copy has an invalid file name.".into(),
        ));
    }
    let expected = verified_digest(&copy.sha256)?;
    let directory = tokio::fs::canonicalize(directory).await?;
    let destination = directory.join(&copy.file_name);
    match tokio::fs::symlink_metadata(&destination).await {
        Ok(_) => return Err(EngineError::NameCollision.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    check_space(&directory, reserve_bytes, copy.size_bytes)?;
    let mut response = client.open_copy(&copy.id).await?;
    if response
        .content_length()
        .is_some_and(|length| length != copy.size_bytes)
    {
        return Err(LanError::CopyMismatch);
    }

    let staging = tempfile::Builder::new()
        .prefix(".bododownload-copy-")
        .tempfile_in(&directory)?;
    let (file, staging) = staging.into_parts();
    let mut output = File::from_std(file);
    let mut digest = Sha256::new(&SHA256);
    let mut remaining = copy.size_bytes;
    let mut batch = Vec::with_capacity(COPY_BUFFER_BYTES);
    while let Some(chunk) = response.chunk().await? {
        let size = chunk.len() as u64;
        remaining = remaining.checked_sub(size).ok_or(LanError::CopyMismatch)?;
        digest.update(&chunk);
        let mut bytes = chunk.as_ref();
        while !bytes.is_empty() {
            let count = bytes.len().min(COPY_BUFFER_BYTES - batch.len());
            batch.extend_from_slice(&bytes[..count]);
            bytes = &bytes[count..];
            if batch.len() == COPY_BUFFER_BYTES {
                check_space(&directory, reserve_bytes, batch.len() as u64)?;
                output.write_all(&batch).await?;
                batch.clear();
            }
        }
    }
    if remaining != 0 || digest_hex(digest) != expected {
        return Err(LanError::CopyMismatch);
    }
    if !batch.is_empty() {
        check_space(&directory, reserve_bytes, batch.len() as u64)?;
        output.write_all(&batch).await?;
    }
    publish_copy(staging, output, &destination).await?;
    #[cfg(unix)]
    tokio::fs::File::open(&directory).await?.sync_all().await?;

    Ok(SavedCopy {
        path: destination,
        size_bytes: copy.size_bytes,
        sha256: expected,
    })
}

async fn publish_copy(
    staging: tempfile::TempPath,
    mut output: File,
    destination: &Path,
) -> Result<(), LanError> {
    // Tokio can defer the final write error until flush. A successful fsync
    // alone does not establish that the last batch reached the file.
    output.flush().await?;
    output.sync_all().await?;
    drop(output);
    bododownload_engine::share_finished(&staging);
    bododownload_engine::publish_new(&staging, destination).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            LanError::Engine(EngineError::NameCollision)
        } else {
            LanError::Io(error)
        }
    })?;
    Ok(())
}

fn verified_digest(digest: &str) -> Result<String, LanError> {
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(LanError::InvalidInput(
            "Enter a valid SHA-256 checksum.".into(),
        ));
    }
    Ok(digest.to_ascii_lowercase())
}

fn digest_hex(digest: Sha256) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(64);
    for &byte in digest.finish().as_ref() {
        hex.push(char::from(HEX[usize::from(byte >> 4)]));
        hex.push(char::from(HEX[usize::from(byte & 15)]));
    }
    hex
}

fn check_space(directory: &Path, reserve: u64, required: u64) -> Result<(), LanError> {
    let available = fs2::available_space(directory)?.saturating_sub(reserve);
    if available < required {
        return Err(EngineError::InsufficientSpace {
            required,
            available,
        }
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_deferred_write_error_never_publishes_a_peer_copy() {
        let directory = tempfile::tempdir().unwrap();
        let staging = tempfile::NamedTempFile::new_in(directory.path())
            .unwrap()
            .into_temp_path();
        let destination = directory.path().join("copy.zip");
        // Queue the last batch on a read-only descriptor. Tokio accepts the
        // bytes into its buffer before the OS reports the failed write.
        let mut output = File::open(&staging).await.unwrap();
        output.write_all(b"last batch").await.unwrap();
        let result = publish_copy(staging, output, &destination).await;
        assert!(matches!(result, Err(LanError::Io(_))));
        assert!(!destination.exists());
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    }
}

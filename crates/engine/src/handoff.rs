//! Transfer only durable ranges. The receiver supplies all paths and validates
//! the original HTTP entity before importing a checkpoint into its own queue.
use super::*;
use crate::integrity::Digests;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt};

const CHUNK: usize = 256 * 1024;
pub const MAX_METADATA: usize = 128 * 1024;

/// Do not serialize engine records. In particular, local paths, peer IDs, and
/// final redirect URLs (which often carry temporary credentials) stay local.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    source_id: String,
    url: String,
    name: String,
    entity: [u8; 32],
    length: u64,
    written: u64,
    segments: Vec<Segment>,
    #[serde(default)]
    digests: Digests,
}

impl Manifest {
    fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.is_empty() || bytes.len() > MAX_METADATA {
            return Err(Error::InvalidStage);
        }
        let mut manifest: Self = serde_json::from_slice(bytes).map_err(|_| Error::InvalidStage)?;
        if manifest.segments.len() > model::MAX_STORED_SEGMENTS
            || manifest.written >= manifest.length
            || manifest.length > i64::MAX as u64
            || !valid_file_name(&manifest.name)
        {
            return Err(Error::InvalidStage);
        }
        manifest.source_id = Uuid::parse_str(&manifest.source_id)
            .map_err(|_| Error::InvalidStage)?
            .to_string();
        http::checkpoint_size(&manifest.segments, manifest.written, manifest.length)?;
        Ok(manifest)
    }

    fn request_id(&self) -> String {
        format!("handoff-{}", self.source_id)
    }
}

fn entity(validator: &Validator) -> [u8; 32] {
    Sha256::new()
        .chain_update(validator.resource.as_bytes())
        .chain_update([0])
        .chain_update(validator.etag.as_bytes())
        .finalize()
        .into()
}

/// Names the file without the signature that some hosts put in a new redirect for every
/// request. It covers what `Validator::same_entity` compares, apart from the length.
fn file_id(validator: &Validator) -> Option<String> {
    let mut address = Url::parse(&validator.resource).ok()?;
    address.set_query(None);
    let id = Sha256::new()
        .chain_update(address.origin().ascii_serialization())
        .chain_update(address.path())
        .chain_update([0])
        .chain_update(validator.etag.as_bytes())
        .finalize();
    Some(id.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Older apps send no file ID and need the exact address.
fn same_file(validator: &Validator, entity_sent: &[u8; 32], id_sent: Option<&str>) -> bool {
    entity(validator) == *entity_sent
        || id_sent.is_some_and(|sent| file_id(validator).as_deref() == Some(sent))
}

pub(super) struct Seed {
    stage: tempfile::TempPath,
    validator: Validator,
    manifest: Manifest,
}

impl Seed {
    /// Space this partial file already holds. Some drives also reserve its gaps.
    pub(super) fn allocated(&self) -> u64 {
        std::fs::File::open(&self.stage)
            .and_then(|file| fs2::FileExt::allocated_size(&file))
            .unwrap_or(0)
            .max(self.manifest.written)
    }

    pub(super) fn install(self, record: &mut Record) -> Result<PathBuf> {
        let path = stage_path(record);
        crate::store::publish_new(&self.stage, &path)?;
        record.download.bytes_written = self.manifest.written;
        record.download.segments = self.manifest.segments;
        record.validator = Some(self.validator);
        record.digests = self.manifest.digests;
        record.preserve_on_resume = true;
        if let Some(remote) = &mut record.remote {
            remote.entity = Some(self.manifest.entity);
        }
        Ok(path)
    }
}

pub struct Outgoing {
    file: tokio::fs::File,
    file_id: Option<String>,
    header: Option<Bytes>,
    segments: std::vec::IntoIter<Segment>,
    remaining: u64,
    reservation: StageReservation,
}

impl Outgoing {
    /// Send this beside the manifest, never in it. Older apps refuse a manifest with a new field.
    pub fn file_id(&self) -> Option<&str> {
        self.file_id.as_deref()
    }

    /// A retry can ask for its receipt without streaming the saved ranges.
    /// Only available before the first call to next_chunk.
    pub fn metadata(&self) -> Result<Bytes> {
        self.header
            .as_ref()
            .map(|h| h.slice(4..))
            .ok_or(Error::InvalidStage)
    }

    /// A length-prefixed manifest, then the saved prefix of each segment in
    /// order. Nothing from preallocation gaps or uncheckpointed tails is sent.
    pub async fn next_chunk(&mut self) -> Result<Option<Bytes>> {
        if self.reservation.control.stop.is_cancelled()
            || self.reservation.engine.waiting_reason().is_some()
        {
            return Err(Error::Stopped);
        }
        if let Some(header) = self.header.take() {
            return Ok(Some(header));
        }
        if self.remaining == 0 {
            let Some(segment) = self.segments.find(|s| s.written > 0) else {
                return Ok(None);
            };
            self.file.seek(io::SeekFrom::Start(segment.start)).await?;
            self.remaining = segment.written;
        }
        let mut chunk = vec![0; self.remaining.min(CHUNK as u64) as usize];
        self.file.read_exact(&mut chunk).await?;
        self.remaining -= chunk.len() as u64;
        Ok(Some(Bytes::from(chunk)))
    }
}

impl Engine {
    pub async fn export_handoff(&self, id: &str) -> Result<Outgoing> {
        if self.waiting_reason().is_some() {
            return Err(Error::Stopped);
        }
        let control = Control::new();
        let record = {
            let mut queue = self.queue();
            let index = queue.index(id)?;
            let record = &queue.records()[index];
            if queue.running.contains_key(id) {
                return Err(Error::StillStopping);
            }
            if record.download.state != DownloadState::Paused || !record.can_replace_source() {
                return Err(Error::NoResumableProgress);
            }
            let record = record.clone();
            queue
                .running
                .insert(id.to_owned(), Run::for_verification(control.clone()));
            record
        };
        let reservation = StageReservation {
            queued: false,
            engine: self.clone(),
            id: id.to_owned(),
            control,
        };
        let validator = record
            .validator
            .as_ref()
            .ok_or(Error::NoResumableProgress)?;
        if record.download.bytes_written >= validator.length || !http::has_reusable_stage(&record) {
            return Err(Error::InvalidStage);
        }
        let file = http::stage_options()
            .read(true)
            .open(stage_path(&record))
            .await?;
        http::validate_stage_file(&file.metadata().await?)?;
        let file_id = file_id(validator);
        let mut digests = record.digests;
        if let Some(expected) = record.expected_sha256 {
            digests.require_sha256(&expected)?;
        }
        let manifest = Manifest {
            source_id: record.download.id,
            url: record.download.url,
            name: record.download.file_name,
            entity: entity(validator),
            length: validator.length,
            written: record.download.bytes_written,
            segments: record.download.segments,
            digests,
        };
        let mut header = vec![0; 4];
        serde_json::to_writer(&mut header, &manifest)?;
        let size = header.len() - 4;
        if size > MAX_METADATA {
            return Err(Error::InvalidStage);
        }
        header[..4].copy_from_slice(&(size as u32).to_be_bytes());
        Ok(Outgoing {
            file,
            file_id,
            header: Some(Bytes::from(header)),
            segments: manifest.segments.into_iter(),
            remaining: 0,
            reservation,
        })
    }

    /// Return only this peer's previous admission. A lost reply must not cost
    /// a second upload, free-space reservation, or access to an expired link.
    pub fn handoff_status(
        &self,
        metadata: &[u8],
        file_id: Option<&str>,
        peer_id: &str,
    ) -> Result<Option<Download>> {
        let manifest = Manifest::parse(metadata)?;
        let url = parse_url(&manifest.url)?;
        self.previous_handoff(&manifest, &url, file_id, peer_id)
    }

    fn previous_handoff(
        &self,
        manifest: &Manifest,
        url: &Url,
        file_id: Option<&str>,
        peer_id: &str,
    ) -> Result<Option<Download>> {
        let key = manifest.request_id();
        let queue = self.queue();
        for record in queue.records() {
            let Some(remote) = &record.remote else {
                continue;
            };
            if remote.peer_id != peer_id || remote.request_id != key {
                continue;
            }
            // Both devices can get a newly signed address for the same file. The computer keeps
            // the first one, and its validator has the latest.
            let current = record.validator.as_ref();
            let same_file = remote.entity == Some(manifest.entity)
                || current.is_some_and(|v| same_file(v, &manifest.entity, file_id));
            let other_file = !same_file && (remote.entity.is_some() || current.is_some());
            if record.download.url != url.as_str()
                || remote.file_name.as_deref() != Some(manifest.name.trim())
                || record.expected_length != Some(manifest.length)
                || other_file
            {
                return Err(Error::RemoteRequestConflict);
            }
            return Ok(Some(queue.snapshot(queue.index(&record.download.id)?)));
        }
        Ok(None)
    }

    /// Consume an authenticated peer's explicit upload. Do not publish a queue
    /// row until the header, origin validator and exact body have all succeeded.
    pub async fn receive_handoff(
        &self,
        mut input: impl AsyncRead + Unpin,
        file_id: Option<&str>,
        directory: &Path,
        reserve_bytes: u64,
        peer_id: &str,
    ) -> Result<Download> {
        if self.waiting_reason().is_some() {
            return Err(Error::Stopped);
        }
        let mut manifest: Manifest = tokio::time::timeout(Duration::from_secs(20), async {
            let n = input.read_u32().await? as usize;
            if n == 0 || n > MAX_METADATA {
                return Err(Error::InvalidStage);
            }
            let mut bytes = vec![0; n];
            input.read_exact(&mut bytes).await?;
            Manifest::parse(&bytes)
        })
        .await
        .map_err(|_| Error::Timeout)??;
        let url = parse_url(&manifest.url)?;
        if let Some(download) = self.previous_handoff(&manifest, &url, file_id, peer_id)? {
            return Ok(download);
        }
        let request_id = manifest.request_id();
        let directory = directory.canonicalize()?;
        let available = self.available_remote_space(&directory, reserve_bytes)?;
        let required = manifest
            .length
            .saturating_add(self.inner.store.publishing_copy(manifest.length));
        if required > available {
            return Err(Error::InsufficientSpace {
                required,
                available,
            });
        }
        self.inner.store.check_container_space(required)?;
        let (validator, digests) = http::handoff_validator(self, &url).await?;
        manifest.digests.merge(&digests)?;
        if validator.length != manifest.length || !same_file(&validator, &manifest.entity, file_id)
        {
            return Err(Error::ReplacementMismatch);
        }
        let target = self
            .inner
            .store
            .private_stages
            .as_deref()
            .unwrap_or(&directory);
        // Reading Downloads on macOS can open a folder prompt that nobody is there to answer.
        #[cfg(not(target_os = "macos"))]
        {
            let abandoned = target.to_path_buf();
            tokio::task::spawn_blocking(move || {
                let day = Duration::from_secs(24 * 60 * 60);
                crate::store::remove_abandoned_uploads(&abandoned, day);
            });
        }
        let (mut file, stage) = tempfile::Builder::new()
            .prefix(".bododownload-")
            .suffix(".incoming")
            .tempfile_in(target)?
            .into_parts();
        #[cfg(windows)]
        crate::store::set_sparse(&file, true);
        let stop = CancellationToken::new();
        let mut buffer = vec![0; CHUNK];
        for segment in &manifest.segments {
            let mut remaining = segment.written;
            let mut offset = segment.start;
            while remaining > 0 {
                if self.waiting_reason().is_some() {
                    return Err(Error::Stopped);
                }
                let size = remaining.min(CHUNK as u64) as usize;
                tokio::time::timeout(
                    Duration::from_secs(30),
                    input.read_exact(&mut buffer[..size]),
                )
                .await
                .map_err(|_| Error::Timeout)??;
                self.wait_for_transfer_budget(size as u64, &stop).await?;
                let path = stage.to_path_buf();
                let engine = self.clone();
                (file, buffer) = tokio::task::spawn_blocking(move || {
                    use std::io::{Seek, Write};
                    engine.write_remote(&path, reserve_bytes, size as u64, || {
                        file.seek(io::SeekFrom::Start(offset))?;
                        file.write_all(&buffer[..size])?;
                        Ok((file, buffer))
                    })
                })
                .await
                .map_err(|_| Error::Worker)??;
                remaining -= size as u64;
                offset += size as u64;
            }
        }
        if tokio::time::timeout(Duration::from_secs(30), input.read(&mut buffer[..1]))
            .await
            .map_err(|_| Error::Timeout)??
            != 0
        {
            return Err(Error::UnexpectedLength);
        }
        tokio::task::spawn_blocking(move || file.sync_all())
            .await
            .map_err(|_| Error::Worker)??;
        let request = AddRequest {
            url: manifest.url.clone(),
            directory: directory
                .to_str()
                .ok_or(Error::InvalidDirectory)?
                .to_owned(),
            file_name: Some(manifest.name.clone()),
            connections: None,
        };
        self.add_remote_seed(
            request,
            manifest.length,
            reserve_bytes,
            peer_id,
            &request_id,
            Some(Seed {
                stage,
                validator,
                manifest,
            }),
        )
        .await
    }
}

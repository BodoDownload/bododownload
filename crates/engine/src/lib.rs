mod http;
mod model;
mod queue;
mod store;

pub use model::{AddRequest, Download, DownloadState, Segment};
pub use queue::CompletedCandidate;

use model::{segments_for, Record, RemoteAdmission, Validator};
use queue::{Control, Queue, Run};
use reqwest::{redirect, Client, Url};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;
use store::{final_path, remove_stage, stage_is_published, stage_path, sync_directory, Store};
#[cfg(target_os = "android")]
use store::{read_publication_identity, rename_no_replace};
use tokio::runtime::Handle;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const DEFAULT_CONNECTIONS: usize = 8;
const MAX_CONNECTIONS: usize = 8;
const ACTIVE_JOBS: usize = 3;
const GLOBAL_STREAMS: usize = 16;
const STREAMS_PER_ORIGIN: usize = 8;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Enter an HTTP or HTTPS URL without embedded credentials.")]
    InvalidUrl,
    #[error("Choose a valid download folder.")]
    InvalidDirectory,
    #[error("Enter a valid file name without path separators.")]
    InvalidFileName,
    #[error("The download was not found.")]
    NotFound,
    #[error("This download cannot be changed while it is {0:?}.")]
    InvalidState(DownloadState),
    #[error("This download has not finished stopping yet.")]
    StillStopping,
    #[error("A file with that name already exists.")]
    NameCollision,
    #[error("The download queue is already open in another process.")]
    QueueInUse,
    #[error("The download queue format version {0} is unsupported.")]
    InvalidQueueVersion(u32),
    #[error("Download operations require a running Tokio runtime.")]
    RuntimeUnavailable,
    #[error("Could not initialize HTTP networking.")]
    HttpInitialization,
    #[error("The server returned HTTP {0}.")]
    HttpStatus(u16),
    #[error("The server returned HTTP {0} after retrying.")]
    RetryStatus(u16, Option<Duration>),
    #[error("The network request failed. Check your connection and try again.")]
    Network,
    #[error("The server took too long to respond.")]
    Timeout,
    #[error("The server changed the file or returned an invalid byte range. Retry to restart.")]
    InvalidRange,
    #[error("The server stopped honoring byte-range requests.")]
    RangeIgnored,
    #[error("The server returned a content encoding this download cannot use.")]
    UnsupportedEncoding,
    #[error("The server closed the connection before sending the expected bytes.")]
    IncompleteBody,
    #[error("The downloaded file size differs from the file reported by the browser.")]
    UnexpectedLength,
    #[error("A remote download requires a positive, supported file size.")]
    InvalidExpectedLength,
    #[error("The remote peer or request identifier is invalid.")]
    InvalidRemoteIdentity,
    #[error(
        "The remote request identifier has already been used with different download details."
    )]
    RemoteRequestConflict,
    #[error("Not enough disk space: {required} bytes required, {available} bytes available.")]
    InsufficientSpace { required: u64, available: u64 },
    #[error("The temporary download file is missing or has changed.")]
    InvalidStage,
    #[error("The download was stopped.")]
    Stopped,
    #[error("The download worker unexpectedly stopped.")]
    Worker,
    #[error("Could not publish the downloaded file in this folder: {0}")]
    Publish(io::Error),
    #[error("File error: {0}")]
    Io(#[from] io::Error),
    #[error("The download queue could not be read or saved: {0}")]
    QueueFormat(#[from] serde_json::Error),
}

#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

struct Inner {
    client: Client,
    store: Store,
    queue: Mutex<Queue>,
    remote_writes: Mutex<()>,
    jobs: Arc<Semaphore>,
    streams: Arc<Semaphore>,
    origins: Mutex<HashMap<String, Weak<Semaphore>>>,
}

impl Engine {
    pub fn open(state_directory: PathBuf) -> Result<Self> {
        let (store, records) = Store::open(state_directory)?;
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(12))
            .read_timeout(Duration::from_secs(25))
            .pool_idle_timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(STREAMS_PER_ORIGIN)
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .redirect(redirect::Policy::custom(|attempt| {
                let downgrade = attempt.url().scheme() == "http"
                    && attempt.previous().iter().any(|url| url.scheme() == "https");
                if attempt.previous().len() >= 5 || downgrade || !valid_url(attempt.url()) {
                    attempt.error("Unsafe or excessive redirect")
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .map_err(|_| Error::HttpInitialization)?;
        Ok(Self {
            inner: Arc::new(Inner {
                client,
                store,
                queue: Mutex::new(Queue::new(records)),
                remote_writes: Mutex::new(()),
                jobs: Arc::new(Semaphore::new(ACTIVE_JOBS)),
                streams: Arc::new(Semaphore::new(GLOBAL_STREAMS)),
                origins: Mutex::new(HashMap::new()),
            }),
        })
    }

    pub fn list(&self) -> Vec<Download> {
        let queue = self.queue();
        (0..queue.records().len())
            .map(|index| queue.snapshot(index))
            .collect()
    }

    /// Return matching completed records from newest to oldest, up to the requested limit.
    pub fn completed_candidates(&self, size_bytes: u64, limit: usize) -> Vec<CompletedCandidate> {
        self.queue().completed_candidates(size_bytes, limit)
    }

    pub fn download(&self, id: &str) -> Result<Download> {
        let queue = self.queue();
        Ok(queue.snapshot(queue.index(id)?))
    }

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

    /// Inspect the response headers without starting a download or writing to disk.
    pub async fn probe_size(&self, url: &str) -> Result<Option<u64>> {
        let url = parse_url(url)?;
        Handle::try_current().map_err(|_| Error::RuntimeUnavailable)?;
        tokio::time::timeout(Duration::from_secs(10), http::probe_size(self, &url))
            .await
            .map_err(|_| Error::Timeout)?
    }

    pub async fn add(&self, request: AddRequest) -> Result<Download> {
        self.add_with_expected_length(request, None).await
    }

    pub async fn add_with_expected_length(
        &self,
        request: AddRequest,
        expected_length: Option<u64>,
    ) -> Result<Download> {
        self.add_request(request, expected_length, None).await
    }

    pub async fn add_remote(
        &self,
        request: AddRequest,
        expected_length: u64,
        reserve_bytes: u64,
        peer_id: &str,
        request_id: &str,
    ) -> Result<Download> {
        if expected_length == 0 || expected_length > i64::MAX as u64 {
            return Err(Error::InvalidExpectedLength);
        }
        if [peer_id, request_id].iter().any(|value| {
            value.is_empty()
                || value.len() > 128
                || !value.bytes().all(|byte| byte.is_ascii_graphic())
        }) {
            return Err(Error::InvalidRemoteIdentity);
        }
        let remote = RemoteAdmission {
            peer_id: peer_id.to_owned(),
            request_id: request_id.to_owned(),
            file_name: request
                .file_name
                .as_deref()
                .map(str::trim)
                .map(str::to_owned),
            reserve_bytes,
        };
        self.add_request(request, Some(expected_length), Some(remote))
            .await
    }

    async fn add_request(
        &self,
        request: AddRequest,
        expected_length: Option<u64>,
        remote: Option<RemoteAdmission>,
    ) -> Result<Download> {
        let runtime = Handle::try_current().map_err(|_| Error::RuntimeUnavailable)?;
        let url = parse_url(&request.url)?;
        if request.directory.trim().is_empty() {
            return Err(Error::InvalidDirectory);
        }
        let directory = tokio::fs::canonicalize(request.directory)
            .await
            .map_err(|_| Error::InvalidDirectory)?;
        if !tokio::fs::metadata(&directory).await?.is_dir() {
            return Err(Error::InvalidDirectory);
        }
        let directory_label = directory
            .to_str()
            .ok_or(Error::InvalidDirectory)?
            .to_owned();
        let name = match request.file_name.as_deref().map(str::trim) {
            Some(name) if valid_file_name(name) => name.to_owned(),
            Some(_) => return Err(Error::InvalidFileName),
            None => url
                .path_segments()
                .and_then(|mut segments| segments.next_back())
                .filter(|name| valid_file_name(name))
                .unwrap_or("download")
                .to_owned(),
        };
        let url = url.to_string();
        let requested_connections = request
            .connections
            .unwrap_or(DEFAULT_CONNECTIONS)
            .clamp(1, MAX_CONNECTIONS);
        let id = Uuid::new_v4().to_string();
        let control = Control::new();
        let download = {
            let mut queue = self.queue();
            if let Some(remote) = &remote {
                if let Some((index, record)) =
                    queue.records().iter().enumerate().find(|(_, record)| {
                        record.remote.as_ref().is_some_and(|existing| {
                            existing.peer_id == remote.peer_id
                                && existing.request_id == remote.request_id
                        })
                    })
                {
                    if record.download.url != url
                        || record.download.directory != directory_label
                        || record.expected_length != expected_length
                        || record.requested_connections != requested_connections
                        || record
                            .remote
                            .as_ref()
                            .and_then(|existing| existing.file_name.as_ref())
                            != remote.file_name.as_ref()
                    {
                        return Err(Error::RemoteRequestConflict);
                    }
                    return Ok(queue.snapshot(index));
                }
                let available =
                    self.remote_space(&queue, &directory, remote.reserve_bytes, None)?;
                let required = expected_length.expect("remote downloads have a length");
                if required > available {
                    return Err(Error::InsufficientSpace {
                        required,
                        available,
                    });
                }
            }
            let file_name = available_name(&name, &directory, &directory_label, queue.records())?;
            let download = Download {
                id: id.clone(),
                url,
                file_name,
                directory: directory_label,
                state: DownloadState::Queued,
                bytes_written: 0,
                total_bytes: if remote.is_some() {
                    expected_length
                } else {
                    None
                },
                speed_bps: 0,
                connections: 0,
                error: None,
                segments: Vec::new(),
            };
            queue.append(
                &self.inner.store,
                Record {
                    download: download.clone(),
                    requested_connections,
                    expected_length,
                    remote,
                    validator: None,
                    ready_to_publish: false,
                    publication_identity: None,
                },
            )?;
            queue.running.insert(id.clone(), Run::new(control.clone()));
            download
        };
        self.spawn(runtime, id, control);
        Ok(download)
    }

    pub fn pause(&self, id: &str) -> Result<Download> {
        let mut queue = self.queue();
        let index = queue.index(id)?;
        let state = queue.records()[index].download.state;
        if matches!(state, DownloadState::Paused | DownloadState::Pausing) {
            return Ok(queue.snapshot(index));
        }
        if !matches!(
            state,
            DownloadState::Queued | DownloadState::Preparing | DownloadState::Downloading
        ) {
            return Err(Error::InvalidState(state));
        }
        self.update(&mut queue, index, |record| {
            record.download.state = DownloadState::Pausing
        })?;
        if let Some(run) = queue.running.get(id) {
            run.control.request(Control::PAUSE);
        }
        Ok(queue.snapshot(index))
    }

    pub fn resume(&self, id: &str) -> Result<Download> {
        let runtime = Handle::try_current().map_err(|_| Error::RuntimeUnavailable)?;
        let control = Control::new();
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
            self.update(&mut queue, index, |record| {
                record.download.state = DownloadState::Queued;
                record.download.error = None;
            })?;
            queue
                .running
                .insert(id.to_owned(), Run::new(control.clone()));
            queue.snapshot(index)
        };
        self.spawn(runtime, id.to_owned(), control);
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
            record.download.error = None;
            record.download.speed_bps = 0;
            record.download.connections = 0;
        })?;
        if let Some(run) = queue.running.get(id) {
            run.control.request(Control::CANCEL);
        } else {
            remove_stage(&queue.records()[index])?;
        }
        Ok(queue.snapshot(index))
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.inner.queue.lock().expect("download queue poisoned")
    }

    fn remote_space(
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

    fn write_remote<T>(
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

    fn update(
        &self,
        queue: &mut Queue,
        index: usize,
        update: impl FnOnce(&mut Record),
    ) -> Result<()> {
        let before = queue.records()[index].clone();
        update(queue.record_mut(index));
        if let Err(error) = self.inner.store.save(queue.records()) {
            *queue.record_mut(index) = before;
            return Err(error);
        }
        Ok(())
    }

    fn spawn(&self, runtime: Handle, id: String, control: Control) {
        let engine = self.clone();
        runtime.spawn(async move {
            let result = engine.run(&id, &control).await;
            engine.finish_run(&id, &control, result);
        });
    }

    async fn run(&self, id: &str, control: &Control) -> Result<()> {
        let _job = acquire(self.inner.jobs.clone(), &control.stop).await?;
        let record = {
            let mut queue = self.queue();
            let index = queue.index(id)?;
            if control.stop.is_cancelled() {
                return Err(Error::Stopped);
            }
            self.update(&mut queue, index, |record| {
                record.download.state = DownloadState::Preparing
            })?;
            queue.records()[index].clone()
        };
        if record.ready_to_publish {
            return self.publish(id, control).await;
        }
        http::run(self, &record, control).await?;
        self.publish(id, control).await
    }

    fn prepare_transfer(
        &self,
        id: &str,
        control: &Control,
        validator: Option<Validator>,
        length: Option<u64>,
        has_stage: bool,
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
        self.update(&mut queue, index, |record| {
            let resume = validator.is_some() && validator == record.validator && has_stage;
            if !resume {
                record.download.segments = length.map_or_else(Vec::new, |length| {
                    segments_for(
                        length,
                        if validator.is_some() {
                            record.requested_connections
                        } else {
                            1
                        },
                    )
                });
                record.download.bytes_written = 0;
            }
            record.download.total_bytes = length;
            record.download.connections = 0;
            record.download.state = DownloadState::Downloading;
            record.validator = validator;
        })?;
        let record = queue.records()[index].clone();
        queue
            .running
            .get_mut(id)
            .expect("active run")
            .reset_progress(&record.download.segments);
        Ok(record)
    }

    fn outlying_range(&self, id: &str) -> Result<Option<usize>> {
        const MIN_PEER_BYTES: u64 = 6 * 1024 * 1024;
        const MIN_BYTES_TO_RESTART: u64 = 8 * 1024 * 1024;

        let queue = self.queue();
        let record = &queue.records()[queue.index(id)?];
        let run = queue.running.get(id).expect("active run");
        if run.active_streams != record.download.segments.len() {
            return Ok(None);
        }

        let Some((index, slowest)) = run
            .written
            .iter()
            .copied()
            .enumerate()
            .min_by_key(|(_, bytes)| *bytes)
        else {
            return Ok(None);
        };
        let segment = &record.download.segments[index];
        let remaining = (segment.end - segment.start).saturating_sub(slowest);
        let healthy_peers = run
            .written
            .iter()
            .copied()
            .enumerate()
            .all(|(peer, bytes)| {
                peer == index || bytes >= MIN_PEER_BYTES.max(slowest.saturating_mul(4))
            });
        Ok((healthy_peers && remaining >= MIN_BYTES_TO_RESTART).then_some(index))
    }

    fn has_large_tail(&self, id: &str) -> Result<bool> {
        const MIN_TAIL_BYTES: u64 = 8 * 1024 * 1024;
        const MAX_STORED_SEGMENTS: usize = 64;

        let queue = self.queue();
        let record = &queue.records()[queue.index(id)?];
        let run = queue.running.get(id).expect("active run");
        let segments = &record.download.segments;
        if segments.len() + record.requested_connections > MAX_STORED_SEGMENTS {
            return Ok(false);
        }
        let mut unfinished = segments
            .iter()
            .zip(&run.written)
            .filter_map(|(segment, written)| {
                let size = segment.end - segment.start;
                let remaining = size.saturating_sub(*written);
                (remaining > 0).then_some((size, remaining))
            });
        let sizeable_tail = unfinished
            .next()
            .is_some_and(|(size, remaining)| remaining >= MIN_TAIL_BYTES.max(size.div_ceil(4)));
        Ok(sizeable_tail && unfinished.next().is_none())
    }

    fn redistribute_tail(&self, id: &str, stop: &CancellationToken) -> Result<Record> {
        let mut queue = self.queue();
        let index = queue.index(id)?;
        if stop.is_cancelled() {
            return Err(Error::Stopped);
        }

        let record = &queue.records()[index];
        let Some((tail_index, tail)) = record
            .download
            .segments
            .iter()
            .enumerate()
            .find(|(_, range)| range.written < range.end - range.start)
        else {
            return Ok(record.clone());
        };
        let prefix_end = tail.start + tail.written;
        let mut replacement = Vec::new();
        if tail.written > 0 {
            replacement.push(Segment {
                start: tail.start,
                end: prefix_end,
                written: tail.written,
            });
        }
        replacement.extend(
            segments_for(tail.end - prefix_end, record.requested_connections)
                .into_iter()
                .map(|part| Segment {
                    start: prefix_end + part.start,
                    end: prefix_end + part.end,
                    written: 0,
                }),
        );

        self.update(&mut queue, index, |record| {
            record
                .download
                .segments
                .splice(tail_index..=tail_index, replacement);
        })?;
        let updated = queue.records()[index].clone();
        queue
            .running
            .get_mut(id)
            .expect("active run")
            .reset_progress(&updated.download.segments);
        Ok(updated)
    }

    fn report(&self, id: &str, segment: Option<usize>, bytes: u64) {
        if let Some(run) = self.queue().running.get_mut(id) {
            run.report(segment, bytes);
        }
    }

    fn stream_started(&self, id: &str) {
        if let Some(run) = self.queue().running.get_mut(id) {
            run.active_streams += 1;
        }
    }

    fn stream_stopped(&self, id: &str) {
        if let Some(run) = self.queue().running.get_mut(id) {
            run.active_streams = run.active_streams.saturating_sub(1);
        }
    }

    fn uncheckpointed_offsets(&self, id: &str) -> Result<Option<Vec<u64>>> {
        let queue = self.queue();
        let record = &queue.records()[queue.index(id)?];
        let run = queue.running.get(id).expect("active run");
        let advanced = record
            .download
            .segments
            .iter()
            .zip(&run.written)
            .any(|(segment, offset)| segment.written != *offset);
        Ok(advanced.then(|| run.written.clone()))
    }

    fn checkpoint_ranges(&self, id: &str, offsets: Vec<u64>) -> Result<()> {
        let mut queue = self.queue();
        let index = queue.index(id)?;
        self.update(&mut queue, index, |record| {
            for (segment, offset) in record.download.segments.iter_mut().zip(offsets) {
                segment.written = offset;
            }
            record.download.bytes_written = record
                .download
                .segments
                .iter()
                .map(|segment| segment.written)
                .sum();
        })
    }

    async fn publish(&self, id: &str, control: &Control) -> Result<()> {
        #[cfg(target_os = "android")]
        let publication_identity = {
            let queue = self.queue();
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
            identity
        };
        let record = {
            let mut queue = self.queue();
            let index = queue.index(id)?;
            if control.stop.is_cancelled() {
                return Err(Error::Stopped);
            }
            let received = queue.running.get(id).expect("active run").received;
            let current = &queue.records()[index];
            let length = if current.ready_to_publish {
                current.download.bytes_written
            } else {
                received
            };
            if current
                .expected_length
                .is_some_and(|expected| expected != length)
            {
                return Err(Error::UnexpectedLength);
            }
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
                #[cfg(target_os = "android")]
                {
                    record.publication_identity = Some(publication_identity);
                }
            })?;
            queue.records()[index].clone()
        };
        let stage = stage_path(&record);
        let output = final_path(&record);
        let already_published = stage_is_published(&record);
        if !already_published {
            #[cfg(target_os = "android")]
            {
                tokio::task::spawn_blocking(move || {
                    let actual =
                        read_publication_identity(&stage).map_err(invalid_missing_stage)?;
                    if actual != publication_identity {
                        return Err(Error::InvalidStage);
                    }
                    rename_no_replace(&stage, &output).map_err(publish_error)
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
                tokio::fs::hard_link(&stage, output)
                    .await
                    .map_err(publish_error)?;
            }
        }
        sync_directory(Path::new(&record.download.directory))?;
        {
            let mut queue = self.queue();
            let index = queue.index(id)?;
            self.update(&mut queue, index, |record| {
                record.download.state = DownloadState::Completed;
                record.download.error = None;
            })?;
        }
        let _ = remove_stage(&record);
        Ok(())
    }

    fn finish_run(&self, id: &str, control: &Control, result: Result<()>) {
        let mut queue = self.queue();
        let index = queue.index(id).expect("active download exists");
        queue.running.remove(id);
        let record = &queue.records()[index];
        let action = control.action();
        if record.download.state == DownloadState::Completed {
            return;
        }
        if action == Control::CANCEL {
            if let Err(error) = remove_stage(record) {
                queue.record_mut(index).download.error = Some(error.to_string());
                let _ = self.inner.store.save(queue.records());
            }
            return;
        }
        let invalid_stage = matches!(result, Err(Error::InvalidStage));
        let invalidate = matches!(
            result,
            Err(Error::InvalidRange | Error::UnsupportedEncoding)
        ) || invalid_stage;
        let error = result.err().map(|error| error.to_string());
        let persisted = self.update(&mut queue, index, |record| {
            record.download.connections = 0;
            if invalidate {
                record.ready_to_publish = false;
                record.publication_identity = None;
                record.validator = None;
                record.download.bytes_written = 0;
                record.download.segments.clear();
            }
            if action == Control::PAUSE {
                record.download.state = DownloadState::Paused;
                record.download.error =
                    error.filter(|message| message != &Error::Stopped.to_string());
            } else {
                record.download.state = DownloadState::Failed;
                record.download.error = error;
            }
        });
        if let Err(error) = persisted {
            let record = queue.record_mut(index);
            record.download.state = DownloadState::Failed;
            record.download.connections = 0;
            record.download.error = Some(error.to_string());
        }
    }

    async fn stream_permits(
        &self,
        url: &Url,
        stop: &CancellationToken,
    ) -> Result<(OwnedSemaphorePermit, OwnedSemaphorePermit)> {
        let origin = {
            let mut origins = self.inner.origins.lock().expect("origin map poisoned");
            origins.retain(|_, semaphore| semaphore.strong_count() != 0);
            let key = url.origin().ascii_serialization();
            if let Some(origin) = origins.get(&key).and_then(Weak::upgrade) {
                origin
            } else {
                let semaphore = Arc::new(Semaphore::new(STREAMS_PER_ORIGIN));
                origins.insert(key, Arc::downgrade(&semaphore));
                semaphore
            }
        };
        let origin = acquire(origin, stop).await?;
        let global = acquire(self.inner.streams.clone(), stop).await?;
        Ok((origin, global))
    }
}

fn remote_remaining(record: &Record) -> u64 {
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

fn shares_destination_space(directory: &Path, other: &Path) -> bool {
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

fn publish_error(error: io::Error) -> Error {
    if error.kind() == io::ErrorKind::AlreadyExists {
        Error::NameCollision
    } else {
        Error::Publish(error)
    }
}

#[cfg(target_os = "android")]
fn invalid_missing_stage(error: Error) -> Error {
    match error {
        Error::Io(error) if error.kind() == io::ErrorKind::NotFound => Error::InvalidStage,
        other => other,
    }
}

async fn acquire(pool: Arc<Semaphore>, stop: &CancellationToken) -> Result<OwnedSemaphorePermit> {
    tokio::select! {
        biased;
        _ = stop.cancelled() => Err(Error::Stopped),
        permit = pool.acquire_owned() => permit.map_err(|_| Error::Worker),
    }
}

fn valid_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

fn parse_url(input: &str) -> Result<Url> {
    let mut url = Url::parse(input.trim()).map_err(|_| Error::InvalidUrl)?;
    if !valid_url(&url) {
        return Err(Error::InvalidUrl);
    }
    url.set_fragment(None);
    Ok(url)
}

pub fn valid_file_name(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&base.as_str())
        || ["COM", "LPT"].iter().any(|prefix| {
            base.strip_prefix(prefix).is_some_and(|suffix| {
                ["1", "2", "3", "4", "5", "6", "7", "8", "9", "¹", "²", "³"].contains(&suffix)
            })
        });
    !name.is_empty()
        && name.len() <= 220
        && name != "."
        && name != ".."
        && !name.ends_with(['.', ' '])
        && !name.to_ascii_lowercase().starts_with(".bododownload-")
        && !name.chars().any(|character| {
            character.is_control()
                || matches!(character, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
                    | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        && !reserved
}

fn available_name(
    name: &str,
    directory: &Path,
    directory_label: &str,
    records: &[Record],
) -> Result<String> {
    let (stem, extension) = name
        .rsplit_once('.')
        .filter(|(left, _)| !left.is_empty())
        .map_or((name, String::new()), |(left, right)| {
            (left, format!(".{right}"))
        });
    for attempt in 0..10_000 {
        let candidate = if attempt == 0 {
            name.to_owned()
        } else {
            format!("{stem} ({attempt}){extension}")
        };
        if records.iter().any(|record| {
            record.download.directory == directory_label
                && record.download.file_name.eq_ignore_ascii_case(&candidate)
                && record.download.state != DownloadState::Canceled
        }) {
            continue;
        }
        match std::fs::symlink_metadata(directory.join(&candidate)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(candidate),
            Err(error) => return Err(error.into()),
            Ok(_) => continue,
        }
    }
    Err(Error::NameCollision)
}

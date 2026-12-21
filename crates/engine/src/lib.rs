mod events;
mod folders;
pub use folders::{file_category, file_folder, file_kind, FileCategory};
pub mod handoff;
mod http;
mod integrity;
mod model;
pub mod native;
mod queue;
mod rate_limit;
mod removal;
mod scheduler;
mod store;

pub use events::TransferEnded;
pub use model::{AddRequest, Download, DownloadErrorCode, DownloadState, LinkProbe, Segment};
pub use queue::CompletedCandidate;
pub use scheduler::{Conditions, QueueEdge, QueueMove, Settings, TransferPolicy};

use model::{now_ms, segments_for, tail_split_counts, Record, RemoteAdmission, Validator};
use queue::{Control, Queue, Run};
use rate_limit::RateLimit;
use reqwest::{redirect, Client, Url};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Duration;
#[cfg(target_os = "android")]
use store::rename_no_replace;
use store::{
    final_path, read_publication_identity, remove_stage, stage_is_published, stage_path,
    sync_directory_async, Store,
};
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const DEFAULT_CONNECTIONS: usize = 8;
const READ_TIMEOUT: Duration = Duration::from_secs(25);
/// Some servers answer a request without a User-Agent with a short placeholder body
/// (CacheFly sends 7 bytes instead of the file), so every request names the app.
pub const USER_AGENT: &str = "BodoDownload (+https://bododownload.com)";
/// The most connections one download may open. A server that refuses ranges still gets one.
pub const MAX_CONNECTIONS: usize = 64;
/// One download can use its full cap against a single server, with room left over for others.
const GLOBAL_STREAMS: usize = 128;
const STREAMS_PER_ORIGIN: usize = MAX_CONNECTIONS;
// Independent HTTP/2 flow-control windows. These do not grant any extra range permits.
const MAX_H2_SESSIONS: usize = 4;
/// How long a range request keeps its connection before it steps aside for a waiting download.
const YIELD_AFTER: Duration = Duration::from_secs(4);

/// Publish a verified private stage through a system content provider.
/// Runs on a blocking worker. A retry for the same id must be idempotent.
pub trait Publisher: Send + Sync {
    fn publish(&self, download: &Download, stage: &Path) -> io::Result<String>;
    fn open(&self, id: &str) -> io::Result<std::fs::File>;
}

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
    #[error("Choose a maximum of 1 to 20 simultaneous downloads.")]
    InvalidActiveCount,
    #[error("Choose a positive speed limit or turn the limit off.")]
    InvalidSpeedLimit,
    #[error("Choose distinct start and end times within the day.")]
    InvalidSchedule,
    #[error("The server sent an invalid or conflicting checksum.")]
    InvalidDigest,
    #[error("Checksum mismatch. The file was not saved. Retry to download a fresh copy.")]
    DigestMismatch,
    #[error("That queue position does not exist.")]
    InvalidQueuePosition,
    #[error("This download is already being removed.")]
    Removing,
    #[error("The file could not be verified. Remove the list entry or move the file yourself.")]
    UnverifiedTrashFile,
    #[error("Could not move the file to the Trash: {0}")]
    Trash(String),
    #[error("This download cannot use a replacement link.")]
    NoResumableProgress,
    #[error("The replacement link could not be verified against the saved file.")]
    ReplacementMismatch,
    #[error("A file with that name already exists.")]
    NameCollision,
    #[error("The download queue is already open in another process.")]
    QueueInUse,
    #[error("This link was just added. Open the existing download or add it again explicitly.")]
    Duplicate,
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
    #[error("Gave a connection to another download.")]
    Yielded,
    #[error("The download worker unexpectedly stopped.")]
    Worker,
    #[error("Could not publish the downloaded file in this folder: {0}")]
    Publish(io::Error),
    #[error("BodoDownload isn't allowed to save in this folder. Allow it in your system's privacy settings, or choose another folder.")]
    FolderAccess,
    #[error("File error: {0}")]
    Io(#[from] io::Error),
    #[error("The download queue could not be read or saved: {0}")]
    QueueFormat(#[from] serde_json::Error),
}

impl Error {
    fn interrupted_network(&self) -> bool {
        matches!(self, Self::Network | Self::Timeout | Self::IncompleteBody)
    }
}

#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

/// Keeps a paused stage immutable while verifying a replacement link or
/// streaming an explicit handoff. Cancellation is finalized when the reader exits.
struct StageReservation {
    engine: Engine,
    id: String,
    control: Control,
    queued: bool,
}

impl Drop for StageReservation {
    fn drop(&mut self) {
        if self.queued {
            return;
        }
        let mut queue = self.engine.queue();
        queue.running.remove(&self.id);
        if self.control.action() == Control::CANCEL {
            let index = queue.index(&self.id).expect("reserved download exists");
            self.engine.clean_canceled_stage(&mut queue, index);
            self.engine.notify_transfer_ended(&queue, index);
        }
    }
}

enum Body {
    Native,
    Ranges {
        validator: Validator,
        has_stage: bool,
    },
    Sequential(Option<model::ChecksumSource>),
}

struct Import<'a> {
    batch: Option<&'a str>,
    allow_copy: bool,
    explicit_directory: bool,
}

struct Inner {
    client: Client,
    native: OnceLock<Arc<dyn native::NativeWorker>>,
    h2_clients: [OnceLock<Option<Client>>; MAX_H2_SESSIONS - 1],
    preview: Mutex<Option<http::preview::Preview>>,
    store: Store,
    queue: Mutex<Queue>,
    remote_writes: Mutex<()>,
    rate_limit: RateLimit,
    streams: Arc<Pool>,
    origins: Mutex<HashMap<String, Weak<Pool>>>,
    transfer_events: tokio::sync::broadcast::Sender<TransferEnded>,
    recovery_notifications: tokio::sync::watch::Sender<u64>,
}

impl Engine {
    pub fn open(state_directory: PathBuf) -> Result<Self> {
        Self::from_store(Store::open(state_directory)?)
    }

    /// Rebind an app-private queue to its current container before recovering
    /// interrupted transfers. The OS can move the entire container on update.
    pub fn open_in_container(
        state_directory: PathBuf,
        downloads: &std::path::Path,
    ) -> Result<Self> {
        Self::from_store(Store::open_at(state_directory, Some(downloads))?)
    }

    /// Opt in to type folders only for the app default. Explicit destinations
    /// and the engine's general-purpose constructors keep their exact paths.
    pub fn open_organized(
        state: PathBuf,
        root: &Path,
        mobile: bool,
        publisher: Option<Arc<dyn Publisher>>,
    ) -> Result<Self> {
        let root = root.canonicalize()?;
        Self::from_store(Store::load(
            state,
            mobile.then_some(root.as_path()),
            Some(root.clone()),
            publisher,
        )?)
    }

    fn http_client(h2_only: bool) -> Result<Client> {
        let builder = Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(12))
            .read_timeout(READ_TIMEOUT)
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
            }));
        let builder = if h2_only {
            // Concurrent streams must share the first handshake on a cold pool.
            // Limit how much the three secondary connections can queue
            // simultaneously on Windows. Keep room for two streams per session.
            let stream = if cfg!(windows) { 2 } else { 8 } * 1024 * 1024;
            builder
                .http2_prior_knowledge()
                .http2_initial_connection_window_size(2 * stream)
                .http2_initial_stream_window_size(stream)
        } else {
            builder
        };
        builder.build().map_err(|_| Error::HttpInitialization)
    }

    fn range_client(&self, session: usize) -> &Client {
        if session == 0 {
            return &self.inner.client;
        }
        self.inner.h2_clients[session - 1]
            .get_or_init(|| Self::http_client(true).ok())
            .as_ref()
            .unwrap_or(&self.inner.client)
    }

    fn from_store((store, records): (Store, Vec<Record>)) -> Result<Self> {
        let settings = store.load_settings()?;
        Ok(Self {
            inner: Arc::new(Inner {
                client: Self::http_client(false)?,
                native: OnceLock::new(),
                h2_clients: Default::default(),
                preview: Mutex::new(None),
                store,
                queue: Mutex::new(Queue::new(records, settings)),
                remote_writes: Mutex::new(()),
                rate_limit: RateLimit::new(settings.speed_limit_bytes_per_second),
                streams: Pool::new(GLOBAL_STREAMS),
                origins: Mutex::new(HashMap::new()),
                transfer_events: tokio::sync::broadcast::channel(64).0,
                recovery_notifications: tokio::sync::watch::channel(0).0,
            }),
        })
    }

    pub fn list(&self) -> Vec<Download> {
        self.queue().snapshots()
    }

    /// Return matching completed records from newest to oldest, up to the requested limit.
    pub fn completed_candidates(&self, size_bytes: u64, limit: usize) -> Vec<CompletedCandidate> {
        self.queue().completed_candidates(size_bytes, limit)
    }

    pub fn download(&self, id: &str) -> Result<Download> {
        let queue = self.queue();
        Ok(queue.snapshot(queue.index(id)?))
    }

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

    /// Inspect an HTTP link without adding a transfer or writing to disk.
    pub async fn probe_link(&self, url: &str) -> Result<LinkProbe> {
        let url = parse_url(url)?;
        Handle::try_current().map_err(|_| Error::RuntimeUnavailable)?;
        tokio::time::timeout(Duration::from_secs(10), http::probe_link(self, &url))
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
        self.add_request(request, expected_length, None, None, None)
            .await
    }

    /// User-initiated imports check again under the admission lock. A second
    /// window or an overlapping paste can arrive after the UI's initial check.
    pub async fn import(
        &self,
        request: AddRequest,
        expected_length: Option<u64>,
        batch: Option<&str>,
        allow_copy: bool,
    ) -> Result<Download> {
        self.add_request(
            request,
            expected_length,
            None,
            None,
            Some(Import {
                batch,
                allow_copy,
                explicit_directory: false,
            }),
        )
        .await
    }

    /// Preserve the desktop picker destination, even when it is the default
    /// download root. Mobile containers must still use a managed category.
    pub async fn import_to_directory(
        &self,
        request: AddRequest,
        expected_length: Option<u64>,
        batch: Option<&str>,
        allow_copy: bool,
    ) -> Result<Download> {
        self.add_request(
            request,
            expected_length,
            None,
            None,
            Some(Import {
                batch,
                allow_copy,
                explicit_directory: true,
            }),
        )
        .await
    }

    pub fn existing(&self, link: &str) -> Option<Download> {
        let url = parse_url(link).ok()?;
        let queue = self.queue();
        queue
            .records()
            .iter()
            .rev()
            .find(|r| r.matches_link(url.as_str()))
            .map(|r| r.download.clone())
    }

    /// Match one paste against one queue snapshot. Keep the latest copy of
    /// each matching link, even when a previous download used a different name.
    pub fn existing_links(&self, links: &[Url]) -> HashMap<String, Download> {
        let wanted = links
            .iter()
            .map(Url::as_str)
            .collect::<std::collections::HashSet<_>>();
        let queue = self.queue();
        let mut matches = HashMap::new();
        for record in queue.records().iter().rev() {
            let url = record.download.url.as_str();
            if !record.removal_pending
                && record.download.state != DownloadState::Canceled
                && wanted.contains(url)
            {
                matches
                    .entry(url.to_owned())
                    .or_insert_with(|| record.download.clone());
                if matches.len() == wanted.len() {
                    break;
                }
            }
        }
        matches
    }

    pub fn batch_members(&self, id: &str) -> Vec<String> {
        let queue = self.queue();
        let Some(batch) = queue
            .index(id)
            .ok()
            .and_then(|i| queue.records()[i].batch.as_ref())
        else {
            return Vec::new();
        };
        queue
            .records()
            .iter()
            .filter(|r| r.batch.as_ref() == Some(batch) && !r.removal_pending)
            .map(|r| r.download.id.clone())
            .collect()
    }

    pub async fn add_remote(
        &self,
        request: AddRequest,
        expected_length: u64,
        reserve_bytes: u64,
        peer_id: &str,
        request_id: &str,
    ) -> Result<Download> {
        self.add_remote_seed(
            request,
            expected_length,
            reserve_bytes,
            peer_id,
            request_id,
            None,
        )
        .await
    }

    async fn add_remote_seed(
        &self,
        request: AddRequest,
        expected_length: u64,
        reserve_bytes: u64,
        peer_id: &str,
        request_id: &str,
        seed: Option<handoff::Seed>,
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
            organized: None,
            file_name: request
                .file_name
                .as_deref()
                .map(str::trim)
                .map(str::to_owned),
            reserve_bytes,
        };
        self.add_request(request, Some(expected_length), Some(remote), seed, None)
            .await
    }

    async fn add_request(
        &self,
        request: AddRequest,
        expected_length: Option<u64>,
        mut remote: Option<RemoteAdmission>,
        seed: Option<handoff::Seed>,
        import: Option<Import<'_>>,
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
        let name = match request.file_name.as_deref().map(str::trim) {
            Some(name) if valid_file_name(name) => name.to_owned(),
            Some(_) => return Err(Error::InvalidFileName),
            None => http::filename::from_url(&url),
        };
        let organized = self.inner.store.organized.as_ref() == Some(&directory)
            && !import.as_ref().is_some_and(|i| i.explicit_directory);
        if !organized && self.inner.store.private_stages.is_some() {
            return Err(Error::InvalidDirectory);
        }
        if let Some(admission) = &mut remote {
            admission.organized = Some(organized);
        }
        let requested_connections = request
            .connections
            .unwrap_or(DEFAULT_CONNECTIONS)
            .clamp(1, MAX_CONNECTIONS);
        let id = Uuid::new_v4().to_string();
        let download = {
            let mut queue = self.queue();
            if import.as_ref().is_some_and(|i| !i.allow_copy)
                && queue.records().iter().any(|r| r.matches_link(url.as_str()))
            {
                return Err(Error::Duplicate);
            }
            if let Some(remote) = &remote {
                if let Some((record, existing)) = queue.records().iter().find_map(|record| {
                    let existing = record.remote.as_ref()?;
                    (existing.peer_id == remote.peer_id && existing.request_id == remote.request_id)
                        .then_some((record, existing))
                }) {
                    // Replays never reclassify an existing file or create a
                    // folder. Older journals stored the resolved path but no
                    // routing flag, including custom and retired categories.
                    let assigned = Path::new(&record.download.directory);
                    let same_destination = match (existing.organized, organized) {
                        (Some(true) | None, true) => {
                            assigned.parent() == Some(directory.as_path())
                                && assigned
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .is_some_and(folders::valid_folder)
                        }
                        (Some(false) | None, false) => assigned == directory,
                        _ => false,
                    };
                    if record.download.url != url.as_str()
                        || !same_destination
                        || record.expected_length != expected_length
                        || record.requested_connections != requested_connections
                        || existing.file_name != remote.file_name
                    {
                        return Err(Error::RemoteRequestConflict);
                    }
                    return Ok(queue.snapshot(queue.index(&record.download.id)?));
                }
            }
            let directory = if organized {
                folders::child(&directory, file_folder(&name))?
            } else {
                directory
            };
            let directory_label = directory
                .to_str()
                .ok_or(Error::InvalidDirectory)?
                .to_owned();
            if let Some(remote) = &remote {
                let available =
                    self.remote_space(&queue, &directory, remote.reserve_bytes, None)?;
                // Imported ranges are already allocated on this volume.
                let required = expected_length
                    .expect("remote downloads have a length")
                    .saturating_sub(seed.as_ref().map_or(0, handoff::Seed::written));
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
                url: url.into(),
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
                error_code: None,
                added_at_ms: now_ms(),
                completed_at_ms: None,
                segments: Vec::new(),
            };
            let order = queue.next_queue_order();
            let mut record = Record {
                download,
                stage_directory: self.inner.store.private_stages.clone(),
                batch: import.and_then(|i| i.batch.map(String::from)),
                queue_order: Some(order),
                requested_connections,
                expected_length,
                remote,
                validator: None,
                digests: Default::default(),
                sequential_source: None,
                preserve_on_resume: false,
                ready_to_publish: false,
                publication_identity: None,
                removal_pending: false,
                resume_on_open: false,
            };
            let imported = seed.map(|seed| seed.install(&mut record)).transpose()?;
            let download = record.download.clone();
            if let Err(error) = queue.append(&self.inner.store, record) {
                if let Some(path) = imported {
                    let _ = std::fs::remove_file(path);
                }
                return Err(error);
            }
            download
        };
        self.dispatch(&runtime);
        Ok(download)
    }

    pub fn pause(&self, id: &str) -> Result<Download> {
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
    /// inspect the partial file but never contacts the server.
    pub fn can_replace_link(&self, id: &str) -> bool {
        let record = {
            let queue = self.queue();
            let Ok(index) = queue.index(id) else {
                return false;
            };
            let record = &queue.records()[index];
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
            let previous = record.clone();
            // Reserve the same slot used by resume so the stage has no concurrent writers.
            queue
                .running
                .insert(id.to_owned(), Run::for_verification(control.clone()));
            previous
        };
        let mut guard = StageReservation {
            engine: self.clone(),
            id: id.to_owned(),
            control: control.clone(),
            queued: false,
        };
        let (validator, digests) =
            http::verify_replacement(self, &url, &previous, &control.stop).await?;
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

    fn spawn(&self, runtime: &Handle, id: String, control: Control) {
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
            })?;
            queue.records()[index].clone()
        };
        if record.ready_to_publish {
            return self.publish(id, control).await;
        }
        let native_lease = native::try_run(self, &record, control).await?;
        if native_lease.is_none() {
            http::run(self, &record, control).await?;
        }
        self.publish(id, control).await
    }

    fn prepare_transfer(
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
        let (validator, has_stage, sequential_source) = match body {
            Body::Native => (None, false, None),
            Body::Ranges {
                validator,
                has_stage,
            } => (Some(validator), has_stage, None),
            Body::Sequential(source) => (None, false, source),
        };
        let resume = has_stage && validator == current.validator;
        // A failed range request can fall back to a full body. A retry can
        // also switch back to ranges. Only merge checksums for the same
        // final URL and strong ETag, independently of partial-file reuse.
        if !current.digests.is_empty() {
            let previous = model::ChecksumSource::key(
                current.validator.as_ref(),
                current.sequential_source.as_ref(),
            );
            let next = model::ChecksumSource::key(validator.as_ref(), sequential_source.as_ref());
            if previous.is_some() && previous == next {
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
            self.inner
                .store
                .check_container_space(total.saturating_sub(written))?;
        }
        self.update(&mut queue, index, |record| {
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

    fn lagging_tail(&self, id: &str, can_switch_sessions: bool) -> Result<Option<usize>> {
        let queue = self.queue();
        let record = &queue.records()[queue.index(id)?];
        let run = queue.running.get(id).expect("active run");
        if run.active_streams != 1 || queue.settings.speed_limit_bytes_per_second.is_some() {
            return Ok(None);
        }
        let mut unfinished = record
            .download
            .segments
            .iter()
            .zip(&run.written)
            .enumerate()
            .filter(|(_, (segment, written))| **written < segment.end - segment.start);
        let Some((index, (segment, &written))) = unfinished.next() else {
            return Ok(None);
        };
        let size = segment.end - segment.start;
        let remaining = size - written;
        Ok((unfinished.next().is_none()
            && remaining >= 2 * 1024 * 1024
            && (can_switch_sessions || written <= size / 2))
            .then_some(index))
    }

    fn can_redistribute_tails(&self, id: &str, allow_multiple: bool) -> Result<bool> {
        let queue = self.queue();
        let record = &queue.records()[queue.index(id)?];
        let run = queue.running.get(id).expect("active run");
        let parts = tail_split_counts(
            &record.download.segments,
            &run.written,
            record.requested_connections,
        );
        Ok(
            (allow_multiple || parts.iter().filter(|&&count| count > 0).count() == 1)
                && parts.iter().any(|&count| count > 1),
        )
    }

    fn redistribute_tails(&self, id: &str, stop: &CancellationToken) -> Result<Record> {
        let mut queue = self.queue();
        let index = queue.index(id)?;
        if stop.is_cancelled() {
            return Err(Error::Stopped);
        }

        let record = &queue.records()[index];
        let written: Vec<_> = record
            .download
            .segments
            .iter()
            .map(|segment| segment.written)
            .collect();
        let parts = tail_split_counts(
            &record.download.segments,
            &written,
            record.requested_connections,
        );
        if parts.iter().all(|&count| count <= 1) {
            return Ok(record.clone());
        }
        let mut replacement = Vec::with_capacity(record.download.segments.len());
        for (tail, count) in record.download.segments.iter().zip(parts) {
            if count <= 1 {
                replacement.push(tail.clone());
                continue;
            }

            let prefix_end = tail.start + tail.written;
            if tail.written > 0 {
                replacement.push(Segment {
                    start: tail.start,
                    end: prefix_end,
                    written: tail.written,
                });
            }
            replacement.extend(segments_for(tail.end - prefix_end, count).into_iter().map(
                |part| Segment {
                    start: prefix_end + part.start,
                    end: prefix_end + part.end,
                    written: 0,
                },
            ));
        }

        self.update(&mut queue, index, |record| {
            record.download.segments = replacement;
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

    fn checkpoint_ranges(&self, id: &str, offsets: Vec<u64>, complete: bool) -> Result<()> {
        let mut queue = self.queue();
        let index = queue.index(id)?;
        let apply = |record: &mut Record| {
            for (segment, offset) in record.download.segments.iter_mut().zip(offsets) {
                segment.written = offset;
            }
            record.download.bytes_written = record
                .download
                .segments
                .iter()
                .map(|segment| segment.written)
                .sum();
        };
        if complete && queue.records()[index].download.state == DownloadState::Downloading {
            // sync_all has finished. The very next transition (publish or a racing
            // pause/error) saves these same offsets. Keep the last durable checkpoint
            // on disk until then, rather than syncing the entire queue twice.
            apply(queue.record_mut(index));
            Ok(())
        } else {
            self.update(&mut queue, index, apply)
        }
    }

    async fn publish(&self, id: &str, control: &Control) -> Result<()> {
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
            let check =
                (!record.digests.is_empty()).then(|| (record.digests.clone(), stage_path(record)));
            if check.is_some() {
                // Network work is complete. A route change during a large
                // local hash must not discard a whole sequential download.
                queue
                    .running
                    .get_mut(id)
                    .expect("active run")
                    .checking_digest = true;
            }
            (identity, check)
        };
        if let Some((digests, stage)) = check {
            digests.verify(stage, control.stop.clone()).await?;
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
        let published_name = if let Some(provider) = self.inner.store.publisher.clone() {
            let download = record.download.clone();
            let name = tokio::task::spawn_blocking(move || {
                let actual = read_publication_identity(&stage).map_err(invalid_missing_stage)?;
                if !publication_identity.matches(actual) {
                    return Err(Error::InvalidStage);
                }
                let name = provider.publish(&download, &stage)?;
                if !valid_file_name(&name) {
                    return Err(Error::InvalidFileName);
                }
                Ok(name)
            })
            .await
            .map_err(|_| Error::Worker)??;
            Some(name)
        } else {
            let already_published = stage_is_published(&record);
            if !already_published {
                #[cfg(target_os = "android")]
                {
                    tokio::task::spawn_blocking(move || {
                        let actual =
                            read_publication_identity(&stage).map_err(invalid_missing_stage)?;
                        if !publication_identity.matches(actual) {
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
                    tokio::fs::hard_link(&stage, &output)
                        .await
                        .map_err(publish_error)?;
                    let actual =
                        read_publication_identity(&output).map_err(invalid_missing_stage)?;
                    if !publication_identity.matches(actual) {
                        return Err(Error::InvalidStage);
                    }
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
                record.resume_on_open = false;
                record.sequential_source = None;
                record.download.mark_completed();
            })?;
        }
        let _ = remove_stage(&record);
        Ok(())
    }

    /// Returns true when a policy interruption or a transient network error
    /// put the job back in the queue without a terminal transfer event.
    fn finish_run(&self, id: &str, control: &Control, result: Result<()>) -> bool {
        let mut queue = self.queue();
        let index = queue.index(id).expect("active download exists");
        queue.running.remove(id);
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
        let invalidate = matches!(result, Err(Error::DigestMismatch))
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
        let order = (deferred || retrying).then(|| queue.next_queue_order());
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

    fn clean_canceled_stage(&self, queue: &mut Queue, index: usize) {
        if let Err(error) = remove_stage(&queue.records()[index]) {
            queue.record_mut(index).download.error = Some(error.to_string());
            let _ = self.inner.store.save(queue.records());
        }
    }

    async fn stream_permits(
        &self,
        url: &Url,
        id: Option<&str>,
        stop: &CancellationToken,
    ) -> Result<Permits> {
        let origin = {
            let mut origins = self.inner.origins.lock().expect("origin map poisoned");
            origins.retain(|_, semaphore| semaphore.strong_count() != 0);
            let key = url.origin().ascii_serialization();
            if let Some(origin) = origins.get(&key).and_then(Weak::upgrade) {
                origin
            } else {
                let pool = Pool::new(STREAMS_PER_ORIGIN);
                origins.insert(key, Arc::downgrade(&pool));
                pool
            }
        };
        let key = id.unwrap_or_default();
        let origin = origin.acquire(key, stop).await?;
        let global = self.inner.streams.acquire(key, stop).await?;
        Ok(Permits {
            origin,
            global,
            since: tokio::time::Instant::now(),
        })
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

fn invalid_missing_stage(error: Error) -> Error {
    match error {
        Error::Io(error) if error.kind() == io::ErrorKind::NotFound => Error::InvalidStage,
        other => other,
    }
}

/// A connection limit that knows which download holds and waits for each slot. One download
/// holding every connection to a site would otherwise keep the next one from even checking its link.
///
/// A freed slot goes to a chosen waiter, not the one that queued first: downloads that already
/// hold connections keep range requests queued, and a slot given up for a newcomer must reach it.
pub(crate) struct Pool {
    state: Mutex<PoolState>,
}

struct PoolState {
    free: usize,
    shares: HashMap<String, Share>,
    waiters: VecDeque<Waiter>,
    next_ticket: u64,
}

struct Waiter {
    ticket: u64,
    key: String,
    grant: oneshot::Sender<Slot>,
}

#[derive(Default)]
struct Share {
    held: usize,
    /// Held slots already promised away that have not been given back yet.
    releasing: usize,
    waiting: usize,
    /// Slots running requests of other downloads already promised to give up for this one.
    promised: usize,
}

impl PoolState {
    /// Forget a key that neither holds nor waits for a slot.
    fn tidy(&mut self, key: &str) {
        if self
            .shares
            .get(key)
            .is_some_and(|share| share.held == 0 && share.waiting == 0)
        {
            self.shares.remove(key);
        }
    }

    /// The waiter a freed slot goes to: one a slot was promised to first, then the one whose
    /// download holds the fewest slots, the earliest on a tie.
    fn next_waiter(&self) -> Option<usize> {
        self.waiters
            .iter()
            .enumerate()
            .min_by_key(|(index, waiter)| {
                let share = &self.shares[&waiter.key];
                (share.promised == 0, share.held, *index)
            })
            .map(|(index, _)| index)
    }
}

impl Pool {
    fn new(size: usize) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(PoolState {
                free: size,
                shares: HashMap::new(),
                waiters: VecDeque::new(),
                next_ticket: 0,
            }),
        })
    }

    fn state(&self) -> MutexGuard<'_, PoolState> {
        self.state.lock().expect("pool poisoned")
    }

    fn slot(self: &Arc<Self>, key: String) -> Slot {
        Slot {
            pool: Arc::clone(self),
            key,
            releasing: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Requests without a download (link checks) share one key and hold nothing for long.
    async fn acquire(self: &Arc<Self>, key: &str, stop: &CancellationToken) -> Result<Slot> {
        /// Leaves the queue when the wait ends without a slot.
        struct Queued<'a>(&'a Pool, u64);
        impl Drop for Queued<'_> {
            fn drop(&mut self) {
                let mut state = self.0.state();
                let Some(index) = state
                    .waiters
                    .iter()
                    .position(|waiter| waiter.ticket == self.1)
                else {
                    return;
                };
                let waiter = state.waiters.remove(index).expect("queued waiter");
                let share = state.shares.get_mut(&waiter.key).expect("waiting share");
                share.waiting -= 1;
                share.promised = share.promised.min(share.waiting);
                state.tidy(&waiter.key);
            }
        }

        let (mut granted, ticket) = {
            let mut guard = self.state();
            let state = &mut *guard;
            let share = state.shares.entry(key.to_owned()).or_default();
            if state.free > 0 {
                share.held += 1;
                state.free -= 1;
                return Ok(self.slot(key.to_owned()));
            }
            share.waiting += 1;
            let (grant, granted) = oneshot::channel();
            let ticket = state.next_ticket;
            state.next_ticket += 1;
            state.waiters.push_back(Waiter {
                ticket,
                key: key.to_owned(),
                grant,
            });
            (granted, ticket)
        };
        // Declared after the receiver, so it leaves the queue before a slot sent too late is
        // dropped with the receiver and handed on.
        let _queued = Queued(self, ticket);
        tokio::select! {
            biased;
            _ = stop.cancelled() => Err(Error::Stopped),
            slot = &mut granted => slot.map_err(|_| Error::Worker),
        }
    }

    /// Promise this slot to a waiting download that holds at least two fewer slots than `key`.
    /// The gap of two stops two downloads from trading the same slot back and forth.
    fn yield_from(&self, slot: &Slot) -> bool {
        let key = slot.key.as_str();
        let mut state = self.state();
        let mine = state
            .shares
            .get(key)
            .map_or(0, |share| share.held - share.releasing);
        let Some(other) = state
            .shares
            .iter_mut()
            .filter(|(other, share)| other.as_str() != key && share.waiting > share.promised)
            .map(|(_, share)| share)
            .filter(|share| share.held + share.promised + 2 <= mine)
            .min_by_key(|share| share.held + share.promised)
        else {
            return false;
        };
        other.promised += 1;
        drop(state);
        self.release(slot);
        true
    }

    /// Count `slot` as already gone, so the next check does not give away a slot twice.
    fn release(&self, slot: &Slot) {
        if !slot
            .releasing
            .swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            if let Some(share) = self.state().shares.get_mut(&slot.key) {
                share.releasing += 1;
            }
        }
    }
}

/// One held slot of a pool; giving it back hands it to the next waiter.
pub(crate) struct Slot {
    pool: Arc<Pool>,
    key: String,
    releasing: std::sync::atomic::AtomicBool,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut state = self.pool.state();
        if let Some(share) = state.shares.get_mut(&self.key) {
            share.held -= 1;
            if *self.releasing.get_mut() {
                share.releasing -= 1;
            }
        }
        state.tidy(&self.key);
        let Some(index) = state.next_waiter() else {
            state.free += 1;
            return;
        };
        let waiter = state.waiters.remove(index).expect("chosen waiter");
        let share = state.shares.get_mut(&waiter.key).expect("waiting share");
        share.waiting -= 1;
        share.promised = share.promised.saturating_sub(1);
        share.held += 1;
        drop(state);
        // A waiter that stopped in between drops this slot, which hands it on again.
        let _ = waiter.grant.send(self.pool.slot(waiter.key));
    }
}

/// The site and global connection slots one request holds.
pub(crate) struct Permits {
    origin: Slot,
    global: Slot,
    since: tokio::time::Instant,
}

impl Permits {
    /// True when this request has had its turn and a download with fewer connections waits.
    pub(crate) fn should_yield(&self) -> bool {
        if self.since.elapsed() < YIELD_AFTER {
            return false;
        }
        if self.origin.pool.yield_from(&self.origin) {
            self.global.pool.release(&self.global);
            true
        } else if self.global.pool.yield_from(&self.global) {
            self.origin.pool.release(&self.origin);
            true
        } else {
            false
        }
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

/// Suggest the same safe name used for an unprobed URL during admission.
/// Invalid links have no suggestion. Unsafe or absent path names use "download".
pub fn suggested_filename(url: &str) -> Option<String> {
    parse_url(url)
        .ok()
        .map(|url| http::filename::from_url(&url))
}

const MAX_NAME_BYTES: usize = 220;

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
        && name.len() <= MAX_NAME_BYTES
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
    let (stem, extension) = folders::split_name(name);
    for attempt in 0..10_000 {
        let candidate = if attempt == 0 {
            name.to_owned()
        } else {
            let suffix = format!(" ({attempt})");
            let budget = MAX_NAME_BYTES - suffix.len();
            let end = stem.floor_char_boundary(budget.saturating_sub(extension.len()));
            if end == 0 {
                // With an exceptionally long extension, keep the suffix
                // visible and never slice through a UTF-8 character.
                format!("{}{suffix}", &name[..name.floor_char_boundary(budget)])
            } else {
                format!("{}{suffix}{extension}", &stem[..end])
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn slot_given_up_for_a_newcomer_skips_requests_queued_before_it() {
        let pool = Pool::new(8);
        let stop = CancellationToken::new();
        let mut first = Vec::new();
        for _ in 0..3 {
            first.push(pool.acquire("first", &stop).await.unwrap());
        }
        let mut second = Vec::new();
        for _ in 0..5 {
            second.push(pool.acquire("second", &stop).await.unwrap());
        }
        let wait = |key: &'static str| {
            let pool = Arc::clone(&pool);
            let stop = stop.clone();
            tokio::spawn(async move { pool.acquire(key, &stop).await })
        };
        // Both holders queue range requests before the newcomer checks its link.
        let queued = [wait("first"), wait("first"), wait("second")];
        tokio::task::yield_now().await;
        let newcomer = wait("");
        tokio::task::yield_now().await;

        let slot = second.pop().unwrap();
        assert!(pool.yield_from(&slot));
        drop(slot);
        let granted = tokio::time::timeout(Duration::from_secs(1), newcomer)
            .await
            .expect("the newcomer did not get the slot")
            .unwrap()
            .unwrap();
        assert_eq!(granted.key, "");
        assert!(queued.iter().all(|task| !task.is_finished()));

        // No other download is now two or more slots behind, so nothing more is given up.
        assert!(!pool.yield_from(&second[0]));
        stop.cancel();
        for task in queued {
            assert!(matches!(task.await.unwrap(), Err(Error::Stopped)));
        }
        drop((first, second, granted));
        let state = pool.state();
        assert_eq!(state.free, 8);
        assert!(state.shares.is_empty() && state.waiters.is_empty());
    }
}

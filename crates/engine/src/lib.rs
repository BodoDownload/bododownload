//! Public entry points and the shared queue. Each feature extends Engine in its own module.
mod admission;
mod connections;
mod events;
mod folders;
pub mod handoff;
mod http;
mod integrity;
mod lifecycle;
mod model;
pub mod native;
mod publication;
mod queue;
mod ranges;
mod rate_limit;
mod relocation;
mod remote;
mod removal;
mod scheduler;
mod store;
mod transfer;

pub use events::{TransferActivity, TransferEnded};
pub use folders::{file_category, file_folder, file_kind, own_folder, FileCategory};
pub use integrity::parse_sha256;
pub use model::{AddRequest, Download, DownloadErrorCode, DownloadState, LinkProbe, Segment};
pub use queue::CompletedCandidate;
pub use scheduler::{Conditions, QueueEdge, QueueMove, Settings, TransferPolicy, MAX_ACTIVE};

use connections::{Permits, Pool};
use model::{Record, Validator};
use queue::{Control, Queue, Run};
use rate_limit::RateLimit;
use reqwest::{redirect, Client, Url};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Duration;
pub use store::{publish_new, share_finished};
use store::{stage_path, Store};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const DEFAULT_CONNECTIONS: usize = 8;
/// New bytes that count as progress. Below this a server could keep a job busy forever.
const WORTHWHILE: u64 = 1024 * 1024;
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
const MAX_H2_SESSIONS: usize = 16;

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
    #[error("Pausing will discard progress. This download will start over.")]
    PauseWouldRestart,
    #[error("This download has not finished stopping yet.")]
    StillStopping,
    #[error("Choose a maximum of 1 to 20 simultaneous downloads.")]
    InvalidActiveCount,
    #[error("Choose between 1 and 64 connections per file.")]
    InvalidConnectionCount,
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
    #[error("The replacement link was not checked: {0}.")]
    Waiting(&'static str),
    #[error("A file with that name already exists.")]
    NameCollision,
    #[error("An unfinished download already uses that file name. Resume or cancel it first.")]
    NameReserved,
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
    #[error("The link returned something other than the file this download started. Saved progress was kept. Check your connection or the link, then retry. Remove the download to start over.")]
    DifferentFile,
    #[error("The server sent a web page instead of the file.")]
    WebPage,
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

/// Every range holds its own file handle, and macOS starts programs with a limit of 256.
fn raise_file_limit() {
    #[cfg(unix)]
    {
        // 20 files with 64 ranges each, their connections and room for the rest of the app.
        const WANTED: libc::rlim_t = 4096;
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: both calls only access this initialized structure.
        unsafe {
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 && limit.rlim_cur < WANTED {
                limit.rlim_cur = WANTED.min(limit.rlim_max);
                libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
            }
        }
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
struct Inner {
    client: Client,
    native: OnceLock<Arc<dyn native::NativeWorker>>,
    mark: OnceLock<fn(&Path)>,
    recover: AtomicBool,
    h2_clients: [OnceLock<Option<Client>>; MAX_H2_SESSIONS - 1],
    preview: Mutex<Option<http::preview::Preview>>,
    store: Store,
    queue: Mutex<Queue>,
    remote_writes: Mutex<()>,
    rate_limit: RateLimit,
    streams: Arc<Pool>,
    origins: Mutex<HashMap<String, Weak<Pool>>>,
    tuning: http::tuning::History,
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
            // A private link must not reach the server it redirects to.
            .referer(false)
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
        raise_file_limit();
        let settings = store.load_settings()?;
        Ok(Self {
            inner: Arc::new(Inner {
                client: Self::http_client(false)?,
                native: OnceLock::new(),
                mark: OnceLock::new(),
                recover: AtomicBool::new(false),
                h2_clients: Default::default(),
                preview: Mutex::new(None),
                store,
                queue: Mutex::new(Queue::new(records, settings)),
                remote_writes: Mutex::new(()),
                rate_limit: RateLimit::new(settings.speed_limit_bytes_per_second),
                streams: Pool::new(GLOBAL_STREAMS),
                origins: Mutex::new(HashMap::new()),
                tuning: Default::default(),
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
    fn record(&self, id: &str) -> Result<model::Record> {
        let queue = self.queue();
        Ok(queue.records()[queue.index(id)?].clone())
    }
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.inner.queue.lock().expect("download queue poisoned")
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

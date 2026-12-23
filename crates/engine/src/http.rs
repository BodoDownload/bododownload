//! Coordinate probes, sequential transfers and concurrent range workers.
mod response;
mod resume;
pub(crate) mod tuning;
mod writer;
use pace::{Pace, RangeRequest};
use response::{
    check_encoding, check_full_body, is_web_page, network_error, parse_content_range, retryable,
    status_error, strong_etag, wait_to_retry, ContentRange,
};
pub(crate) use resume::{
    checkpoint_size, handoff_validator, has_reusable_stage, verify_replacement,
};
use resume::{durable_stage_size, replacement_error};
use writer::Progress;

pub(crate) mod filename;
mod pace;
pub(super) mod preview;
#[cfg(test)]
mod session_tests;

use crate::integrity::Digests;
use crate::model::{Record, Split, Validator};
use crate::store::{stage_path, sync_directory_async};
use crate::{Body, Control, Engine, Error, LinkProbe, Result, Segment};

use reqwest::header::{ACCEPT_ENCODING, CONTENT_RANGE, ETAG, IF_RANGE, RANGE};
use reqwest::{Response, StatusCode, Url};
use std::collections::HashMap;
use std::fs::File as StdFile;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::fs::{File, OpenOptions};
use tokio::io::AsyncSeekExt;
use tokio::sync::Notify;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

const WRITE_BATCH_BYTES: usize = 256 * 1024;
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(4);
const MAX_CHECKPOINT_DELAY: Duration = Duration::from_secs(16);
const RETRIES: u32 = 3;

/// Shared across the ranges of a file, including any redistributed suffixes.
struct Peers {
    gate: tuning::Gate,
    validator: Validator,
    sessions: AtomicUsize,
    retired: AtomicUsize,
    /// How often each lagging range moved to another session.
    moves: Mutex<HashMap<usize, usize>>,
    receiving: AtomicUsize,
    /// How many ranges have stopped receiving so far.
    ended: AtomicUsize,
    freed: Notify,
}

impl Peers {
    #[cfg(test)]
    fn new(validator: Validator, sessions: usize) -> Self {
        Self::with_gate(
            validator,
            sessions,
            tuning::Gate::new(String::new(), crate::MAX_CONNECTIONS, 0..0, None),
        )
    }

    fn with_gate(validator: Validator, sessions: usize, gate: tuning::Gate) -> Self {
        Self {
            gate,
            validator,
            sessions: AtomicUsize::new(sessions),
            retired: AtomicUsize::new(usize::MAX),
            moves: Mutex::default(),
            receiving: AtomicUsize::new(0),
            ended: AtomicUsize::new(0),
            freed: Notify::new(),
        }
    }

    fn session(&self, segment: usize) -> usize {
        let width = self.sessions.load(Ordering::Relaxed);
        let moved = self
            .moves
            .lock()
            .expect("moved ranges")
            .get(&segment)
            .copied();
        let assigned = (segment + moved.unwrap_or(0)) % width;
        if width > 1 && assigned == self.retired.load(Ordering::Relaxed) {
            // Spread the displaced streams over the other established sessions.
            (assigned + 1 + (segment / width) % (width - 1)) % width
        } else {
            assigned
        }
    }

    // A slow TCP connection delays several HTTP/2 streams together. The
    // single-range outlier check cannot distinguish these from healthy peers.
    fn retire_slow_session(&self, engine: &Engine, id: &str) -> Option<usize> {
        let width = self.sessions.load(Ordering::Relaxed);
        if width <= 1 {
            return None;
        }
        let queue = engine.queue();
        let run = queue.running.get(id)?;
        if run.active_streams != run.written.len()
            || queue.settings.speed_limit_bytes_per_second.is_some()
        {
            return None;
        }
        let slow = slow_session(&run.written, width)?;
        self.retired.store(slow, Ordering::Relaxed);
        Some(slow)
    }

    fn fallback(&self, error: &Error) {
        if retryable(error) {
            // Keep validated bytes and healthy in-flight requests. Retries and any
            // redistributed suffixes use the pool that successfully probed the URL.
            self.sessions.store(1, Ordering::Relaxed);
        }
    }

    fn receiving(&self) -> usize {
        self.receiving.load(Ordering::Acquire)
    }

    fn ended(&self) -> usize {
        self.ended.load(Ordering::Acquire)
    }
}

fn slow_session(written: &[u64], width: usize) -> Option<usize> {
    if written.len() < 2 * width {
        return None;
    }
    // Require every stream on this connection to be far behind every
    // other stream. Avoid restarting an individual laggard's healthy siblings.
    let slow = written.iter().enumerate().min_by_key(|(_, n)| *n)?.0 % width;
    let best = written.iter().skip(slow).step_by(width).max()?;
    let floor = best.saturating_mul(4).max(6 * 1024 * 1024);
    written
        .iter()
        .enumerate()
        .all(|(i, &n)| i % width == slow || n >= floor)
        .then_some(slow)
}

/// Counts one range as receiving until it ends, however it ends.
struct Receiving<'a>(&'a Peers);

impl<'a> Receiving<'a> {
    fn new(peers: &'a Peers) -> Self {
        peers.receiving.fetch_add(1, Ordering::AcqRel);
        Self(peers)
    }
}

impl Drop for Receiving<'_> {
    fn drop(&mut self) {
        self.0.receiving.fetch_sub(1, Ordering::AcqRel);
        self.0.ended.fetch_add(1, Ordering::AcqRel);
        self.0.freed.notify_waiters();
    }
}

struct Limited {
    response: Response,
    permits: crate::Permits,
    _active: Option<ActiveStream>,
}

#[derive(Clone, Copy)]
struct RangeWorker<'a> {
    id: &'a str,
    peers: &'a Peers,
    segment: usize,
}

struct ActiveStream {
    engine: Engine,
    id: String,
}

impl ActiveStream {
    fn new(engine: &Engine, id: &str) -> Self {
        engine.stream_started(id);
        Self {
            engine: engine.clone(),
            id: id.to_owned(),
        }
    }
}

impl Drop for ActiveStream {
    fn drop(&mut self) {
        self.engine.stream_stopped(&self.id);
    }
}

enum Probe {
    Ranges(Validator, reqwest::Version, Digests),
    Sequential(Box<Limited>),
}

pub(crate) async fn probe_size(engine: &Engine, url: &Url) -> Result<Option<u64>> {
    let stop = CancellationToken::new();
    let limited = get(engine, url, Some("bytes=0-0".into()), None, None, &stop).await?;
    probe_total_bytes(&limited.response)
}

pub(crate) async fn probe_link(engine: &Engine, url: &Url) -> Result<LinkProbe> {
    engine.inner.preview.lock().expect("link preview").take();
    let stop = CancellationToken::new();
    let mut limited = get(engine, url, Some("bytes=0-0".into()), None, None, &stop).await?;
    let response = &mut limited.response;
    let total_bytes = probe_total_bytes(response)?;
    let range = total_bytes
        .filter(|_| response.status() == StatusCode::PARTIAL_CONTENT)
        .zip(strong_etag(response));
    let resumable = range.is_some();
    if let Some((length, etag)) = range {
        verify_probe_byte(response, &stop).await?;
        if response.url() == url {
            let digests = Digests::from_headers(response.headers(), length == 1)?;
            preview::remember(engine, url, length, etag, response.version(), digests);
        }
    }
    let mut final_url = response.url().clone();
    final_url.set_fragment(None);
    Ok(LinkProbe {
        file_name: filename::suggest(response.headers(), &final_url),
        total_bytes,
        resumable,
        final_url: final_url.into(),
    })
}

fn probe_total_bytes(response: &Response) -> Result<Option<u64>> {
    match response.status() {
        StatusCode::OK => {
            check_full_body(response)?;
            Ok(response.content_length())
        }
        StatusCode::PARTIAL_CONTENT => {
            check_encoding(response)?;
            if response.content_length().is_some_and(|length| length != 1) {
                return Err(Error::InvalidRange);
            }
            if let Some(range) = parse_content_range(response) {
                if range.start == 0 && range.end == 1 {
                    return Ok(Some(range.total));
                }
            } else if response
                .headers()
                .get(CONTENT_RANGE)
                .is_some_and(|header| header.as_bytes() == b"bytes 0-0/*")
            {
                return Ok(None);
            }
            Err(Error::InvalidRange)
        }
        StatusCode::RANGE_NOT_SATISFIABLE
            if response
                .headers()
                .get(CONTENT_RANGE)
                .is_some_and(|header| header.as_bytes() == b"bytes */0") =>
        {
            Ok(Some(0))
        }
        status if status.is_success() => Ok(None),
        _ => Err(status_error(response)),
    }
}

pub(crate) async fn run(engine: &Engine, previous: &Record, control: &Control) -> Result<()> {
    crate::store::check_directory(&stage_path(previous)).await?;
    let url = Url::parse(&previous.download.url).map_err(|_| Error::InvalidUrl)?;
    if let Some(preview) = preview::take(engine, previous) {
        if inspect_stage(&stage_path(previous)).await?.is_none() {
            match run_with_probe(engine, previous, control, &url, preview).await {
                // Conditional requests still validate the entity. If the preview
                // went stale, all writers have settled. Probe the link again.
                Err(
                    Error::InvalidRange
                    | Error::DifferentFile
                    | Error::RangeIgnored
                    | Error::UnsupportedEncoding,
                ) if !control.stop.is_cancelled() => {}
                result => return result,
            }
        }
    }
    // The preview may have saved ranges by now. Another page must not replace them.
    let mut record = engine.record(&previous.download.id)?;
    loop {
        let result = run_once(engine, &record, control, &url).await;
        if !matches!(result, Err(Error::HttpStatus(401 | 403 | 404 | 410))) {
            return result;
        }
        // The link can redirect to an address that expires before the file is complete. Ask
        // the link for a new one as long as the last one was useful.
        let current = engine.record(&previous.download.id)?;
        let redirected = current
            .validator
            .as_ref()
            .is_some_and(|validator| validator.resource != url.as_str());
        if !redirected
            || current.download.bytes_written < record.download.bytes_written + crate::WORTHWHILE
        {
            return result;
        }
        wait_to_retry(0, &Error::Network, &control.stop).await?;
        record = current;
    }
}

async fn run_once(engine: &Engine, previous: &Record, control: &Control, url: &Url) -> Result<()> {
    let probe = probe(engine, url, &control.stop, previous.preserve_on_resume)
        .await
        .map_err(|error| match error {
            error if previous.preserve_on_resume => replacement_error(error),
            Error::UnsupportedEncoding if saved_entity(previous).is_some() => Error::DifferentFile,
            error => error,
        })?;
    let result = run_with_probe(engine, previous, control, url, probe).await;
    if previous.preserve_on_resume {
        return result.map_err(replacement_error);
    }
    let result = if matches!(result, Err(Error::RangeIgnored)) {
        // Every range writer has settled. Request a fresh body and reset the stage before writing it.
        let current = engine.record(&previous.download.id)?;
        transfer_sequential(
            engine,
            &previous.download.id,
            url,
            &stage_path(previous),
            None,
            saved_entity(&current),
            control,
        )
        .await
    } else {
        result
    };
    // The saved bytes came without an encoding, so an encoded body is another page.
    if matches!(result, Err(Error::UnsupportedEncoding))
        && saved_entity(&engine.record(&previous.download.id)?).is_some()
    {
        return Err(Error::DifferentFile);
    }
    result
}

/// The file whose saved bytes a whole-body response would replace.
fn saved_entity(record: &Record) -> Option<&Validator> {
    record
        .validator
        .as_ref()
        .filter(|_| record.download.bytes_written > 0)
}

async fn run_with_probe(
    engine: &Engine,
    previous: &Record,
    control: &Control,
    url: &Url,
    probe: Probe,
) -> Result<()> {
    let stage = stage_path(previous);
    let id = &previous.download.id;
    let (validator, protocol, digests) = match probe {
        Probe::Ranges(validator, protocol, digests) => (validator, protocol, digests),
        Probe::Sequential(_) if previous.preserve_on_resume => {
            return Err(Error::ReplacementMismatch);
        }
        Probe::Sequential(response) => {
            let saved = saved_entity(previous);
            return transfer_sequential(engine, id, url, &stage, Some(*response), saved, control)
                .await;
        }
    };
    // The probe keeps no headers. Look again before the first byte of a captured file.
    if previous.download.bytes_written == 0 && previous.refuses_page(Some(validator.length)) {
        let range = Some("bytes=0-0".into());
        let first = get(engine, url, range, None, None, &control.stop).await?;
        if first.response.status().is_success() && is_web_page(&first.response) {
            return Err(Error::WebPage);
        }
    }
    let old_stage = inspect_stage(&stage).await?;
    let same_entity = previous
        .validator
        .as_ref()
        .is_some_and(|saved| saved.same_entity(&validator));
    let preserve = if previous.preserve_on_resume {
        if !same_entity {
            return Err(Error::ReplacementMismatch);
        }
        let required = durable_stage_size(previous, validator.length)?;
        if !old_stage.is_some_and(|size| (required..=validator.length).contains(&size)) {
            return Err(Error::InvalidStage);
        }
        true
    } else {
        // A damaged journal can have the expected byte count but overlap
        // ranges or leave gaps. Validate the layout before trusting offsets.
        same_entity
            && durable_stage_size(previous, validator.length).is_ok_and(|required| {
                old_stage.is_some_and(|size| (required..=validator.length).contains(&size))
            })
    };
    let record = engine.prepare_transfer(
        id,
        control,
        Body::Ranges {
            validator: validator.clone(),
            has_stage: preserve,
        },
        Some(validator.length),
        digests,
    )?;

    // Set the persisted generation before creating or truncating its staging file.
    let file = open_stage(&stage, old_stage.is_some(), !preserve, &control.stop).await?;
    let file = file.into_std().await;
    let local = record.remote.is_none();
    let length = validator.length;
    let checkpoint_file = on_disk(move || {
        #[cfg(windows)]
        crate::store::set_sparse(&file, true);
        // Only the coverage journal tracks completed ranges, even after a resize.
        if local && file.metadata()?.len() != length {
            file.set_len(length)?;
        }
        Ok(Arc::new(file))
    })
    .await?;
    transfer_ranges(
        engine,
        record,
        &stage,
        protocol,
        &checkpoint_file,
        &control.stop,
    )
    .await
}

async fn transfer_sequential(
    engine: &Engine,
    id: &str,
    url: &Url,
    stage: &Path,
    mut first_response: Option<Limited>,
    saved: Option<&Validator>,
    control: &Control,
) -> Result<()> {
    let mut attempt = 0;

    loop {
        let result = async {
            let mut response = match first_response.take() {
                Some(response) => response,
                None => get_sequential(engine, url, &control.stop).await?,
            };
            let length = response.response.content_length();
            // A sign-in or captive portal page also answers 200. Never trade saved bytes for it.
            if saved.is_some_and(|saved| {
                length != Some(saved.length)
                    && strong_etag(&response.response).as_ref() != Some(&saved.etag)
            }) {
                return Err(Error::DifferentFile);
            }
            if engine.record(id)?.refuses_page(length) && is_web_page(&response.response) {
                return Err(Error::WebPage);
            }
            let stage_exists = inspect_stage(stage).await?.is_some();
            // A full-body retry has no validated offsets. Record fresh progress before replacing it.
            let digests = Digests::from_headers(response.response.headers(), true)?;
            let source = strong_etag(&response.response).map(|etag| crate::model::ChecksumSource {
                resource: response.response.url().to_string(),
                etag,
            });
            let record =
                engine.prepare_transfer(id, control, Body::Sequential(source), length, digests)?;
            let file = open_stage(stage, stage_exists, true, &control.stop).await?;
            let _active = ActiveStream::new(engine, id);
            let file = Arc::new(file.into_std().await);
            let segment = (!record.download.segments.is_empty()).then_some(0);
            let guard = record
                .remote
                .as_ref()
                .map(|remote| (stage, remote.reserve_bytes));
            let mut progress = Progress::new(engine, id, segment, 0, guard);
            progress
                .copy(
                    &mut response.response,
                    &file,
                    record.download.total_bytes,
                    &control.stop,
                    None,
                )
                .await?;
            on_disk(move || {
                // A server can fall back to a whole body after starting ranges.
                #[cfg(windows)]
                if stage_exists {
                    crate::store::set_sparse(&file, false);
                }
                Ok(file.sync_all()?)
            })
            .await
        }
        .await;
        match result {
            Err(error) if attempt < RETRIES && retryable(&error) => {
                wait_to_retry(attempt, &error, &control.stop).await?;
                attempt += 1;
            }
            result => return result,
        }
    }
}

async fn inspect_stage(path: &Path) -> Result<Option<u64>> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) if metadata.file_type().is_file() => Ok(Some(metadata.len())),
        Ok(_) => Err(Error::InvalidStage),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

async fn open_stage(
    path: &Path,
    exists: bool,
    truncate: bool,
    stop: &CancellationToken,
) -> Result<File> {
    // Opening can block for as long as the OS shows a folder-access prompt (macOS asks before
    // the first write to Downloads). Pause and delete must still work while it waits.
    tokio::select! {
        biased;
        _ = stop.cancelled() => Err(Error::Stopped),
        file = open_stage_now(path, exists, truncate) => file,
    }
}

async fn open_stage_now(path: &Path, exists: bool, truncate: bool) -> Result<File> {
    crate::store::check_directory(path).await?;
    let file = stage_options()
        .write(true)
        .create_new(!exists)
        .open(path)
        .await
        .map_err(folder_error)?;
    validate_stage_file(&file.metadata().await?)?;
    if truncate {
        file.set_len(0).await?;
    }
    if !exists {
        let directory = path
            .parent()
            .expect("staging file has a parent")
            .to_path_buf();
        sync_directory_async(directory)
            .await
            .map_err(folder_error)?;
    }
    Ok(file)
}

fn folder_error(error: std::io::Error) -> Error {
    match error.kind() {
        std::io::ErrorKind::PermissionDenied => Error::FolderAccess,
        _ => error.into(),
    }
}

pub(crate) fn stage_options() -> OpenOptions {
    #[allow(unused_mut)]
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    options
}

pub(crate) fn validate_stage_file(metadata: &std::fs::Metadata) -> Result<()> {
    if !metadata.is_file() {
        return Err(Error::InvalidStage);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(Error::InvalidStage);
        }
    }
    Ok(())
}

async fn probe(
    engine: &Engine,
    url: &Url,
    stop: &CancellationToken,
    require_ranges: bool,
) -> Result<Probe> {
    let mut attempt = 0;
    loop {
        match probe_once(engine, url, stop, require_ranges).await {
            Err(error) if attempt < RETRIES && retryable(&error) => {
                wait_to_retry(attempt, &error, stop).await?;
                attempt += 1;
            }
            result => return result,
        }
    }
}

async fn probe_once(
    engine: &Engine,
    url: &Url,
    stop: &CancellationToken,
    require_ranges: bool,
) -> Result<Probe> {
    let mut response = get(engine, url, Some("bytes=0-0".into()), None, None, stop).await?;
    match response.response.status() {
        StatusCode::OK | StatusCode::RANGE_NOT_SATISFIABLE if require_ranges => {
            Err(Error::ReplacementMismatch)
        }
        StatusCode::OK => {
            check_full_body(&response.response)?;
            Ok(Probe::Sequential(Box::new(response)))
        }
        StatusCode::PARTIAL_CONTENT => {
            check_encoding(&response.response)?;
            if !require_ranges && probe_total_bytes(&response.response)?.is_none() {
                // Ranges need a known size. Request the whole body, as a browser does.
                drop(response);
                return get_sequential(engine, url, stop)
                    .await
                    .map(|response| Probe::Sequential(Box::new(response)));
            }
            let range = parse_content_range(&response.response).ok_or(Error::InvalidRange)?;
            if range.start != 0 || range.end != 1 {
                return Err(Error::InvalidRange);
            }
            if let Some(etag) = strong_etag(&response.response) {
                verify_probe_byte(&mut response.response, stop).await?;
                return Ok(Probe::Ranges(
                    Validator {
                        resource: response.response.url().to_string(),
                        etag,
                        length: range.total,
                    },
                    response.response.version(),
                    Digests::from_headers(response.response.headers(), range.total == 1)?,
                ));
            }
            if require_ranges {
                return Err(Error::ReplacementMismatch);
            }
            drop(response);
            get_sequential(engine, url, stop)
                .await
                .map(|response| Probe::Sequential(Box::new(response)))
        }
        StatusCode::RANGE_NOT_SATISFIABLE => {
            let empty = response
                .response
                .headers()
                .get(CONTENT_RANGE)
                .is_some_and(|header| header.as_bytes() == b"bytes */0");
            if !empty {
                return Err(Error::InvalidRange);
            }
            drop(response);
            get_sequential(engine, url, stop)
                .await
                .map(|response| Probe::Sequential(Box::new(response)))
        }
        _ => Err(status_error(&response.response)),
    }
}

async fn get_sequential(engine: &Engine, url: &Url, stop: &CancellationToken) -> Result<Limited> {
    let response = get(engine, url, None, None, None, stop).await?;
    if response.response.status() != StatusCode::OK {
        return Err(status_error(&response.response));
    }
    check_full_body(&response.response)?;
    Ok(response)
}

async fn get(
    engine: &Engine,
    url: &Url,
    range: Option<String>,
    etag: Option<&str>,
    worker: Option<RangeWorker<'_>>,
    stop: &CancellationToken,
) -> Result<Limited> {
    let id = worker.map(|w| w.id);
    let permits = engine.stream_permits(url, id, stop).await?;
    let active = id.map(|id| ActiveStream::new(engine, id));
    // A peer may have fallen back while this range waited for a permit.
    let session = worker.map_or(0, |w| w.peers.session(w.segment));
    let mut request = engine
        .range_client(session)
        .get(url.clone())
        .header(ACCEPT_ENCODING, "identity");
    if let Some(range) = range {
        request = request.header(RANGE, range);
    }
    if let Some(etag) = etag {
        request = request.header(IF_RANGE, etag);
    }
    let response = tokio::select! {
        biased;
        _ = stop.cancelled() => return Err(Error::Stopped),
        result = request.send() => result.map_err(network_error)?,
    };
    if session != 0 && response.status() == StatusCode::MISDIRECTED_REQUEST {
        // A different edge may decline the extra session. Try the probe's pool
        // through the regular retry budget, where another 421 remains terminal.
        return Err(Error::RetryStatus(421, None));
    }
    Ok(Limited {
        response,
        permits,
        _active: active,
    })
}

// The server has already negotiated HTTP/2 and supplied a strong validator.
// Keep small, rate-limited, and mobile transfers on the probe's connection.
fn session_count(protocol: reqwest::Version, bytes: u64, streams: usize, limited: bool) -> usize {
    if cfg!(any(target_os = "android", target_os = "ios"))
        || protocol != reqwest::Version::HTTP_2
        || limited
    {
        return 1;
    }
    let useful = bytes / (64 * 1024 * 1024);
    (useful.min(crate::MAX_H2_SESSIONS as u64) as usize)
        .min(streams / 2)
        .max(1)
}

struct RangePlan {
    changes: tokio::sync::watch::Receiver<usize>,
    limit: usize,
    allow_redistribution: bool,
    /// Another request can use another connection.
    movable: bool,
}

async fn transfer_ranges(
    engine: &Engine,
    mut record: Record,
    stage: &Path,
    protocol: reqwest::Version,
    checkpoint_file: &Arc<StdFile>,
    stop: &CancellationToken,
) -> Result<()> {
    let id = record.download.id.clone();
    let mut changes = engine.watch_range_limit(&id)?;
    let limit = *changes.borrow_and_update();
    let make_peers = |record: &Record, limit, automatic: bool| {
        let validator = record.validator.as_ref().expect("range validator");
        let remaining = validator
            .length
            .saturating_sub(record.download.bytes_written);
        let restricted =
            record.remote.is_some() || engine.settings().speed_limit_bytes_per_second.is_some();
        let sessions = session_count(protocol, remaining, limit, restricted);
        let gate = tuning::Gate::for_file(
            engine,
            &validator.resource,
            limit,
            record.download.bytes_written..validator.length,
            automatic && !restricted,
        )?;
        Ok::<_, Error>(Arc::new(Peers::with_gate(
            validator.clone(),
            sessions,
            gate,
        )))
    };
    let mut peers = make_peers(&record, limit, true)?;
    let initial_count = record.download.segments.len();
    if initial_count < limit || record.download.bytes_written > 0 {
        record = engine.redistribute_tails(&id, stop, limit, Split::ConnectionLimit)?;
    }
    let mut plan = RangePlan {
        changes,
        limit,
        allow_redistribution: record.download.segments.len() == initial_count,
        movable: false,
    };
    loop {
        plan.movable =
            protocol != reqwest::Version::HTTP_2 || peers.sessions.load(Ordering::Relaxed) > 1;
        peers.moves.lock().expect("moved ranges").clear();
        let result = transfer_wave(
            engine,
            &record,
            stage,
            &peers,
            checkpoint_file,
            stop,
            &mut plan,
        )
        .await;
        settle_wave(engine, &id, checkpoint_file, &result).await?;
        if !result? {
            return Ok(());
        }
        // All writers have stopped and their successful writes are durable.
        // Coalesce edits made during the flush before starting any new requests.
        let next = *plan.changes.borrow_and_update();
        let reason = if next == plan.limit {
            Split::IdleWorkers
        } else {
            Split::ConnectionLimit
        };
        record = engine.redistribute_tails(&id, stop, next, reason)?;
        if reason == Split::ConnectionLimit {
            plan.limit = next;
            peers = make_peers(&record, next, false)?;
        }
        plan.allow_redistribution = false;
    }
}

async fn settle_wave(
    engine: &Engine,
    id: &str,
    file: &Arc<StdFile>,
    result: &Result<bool>,
) -> Result<()> {
    if matches!(
        result,
        Err(Error::InvalidRange | Error::RangeIgnored | Error::UnsupportedEncoding)
    ) {
        return Ok(());
    }
    sync_ranges(engine, id, file, matches!(result, Ok(false))).await
}

async fn sync_ranges(
    engine: &Engine,
    id: &str,
    file: &Arc<StdFile>,
    final_sync: bool,
) -> Result<()> {
    let offsets = engine.uncheckpointed_offsets(id)?;
    if offsets.is_none() && !final_sync {
        return Ok(());
    }
    // Capture only bytes acknowledged by successful writes before the sync starts.
    let file = Arc::clone(file);
    let engine = engine.clone();
    let id = id.to_owned();
    on_disk(move || {
        if final_sync {
            #[cfg(windows)]
            crate::store::set_sparse(&file, false);
            file.sync_all()?;
        } else {
            file.sync_data()?;
        }
        if let Some(offsets) = offsets {
            engine.checkpoint_ranges(&id, offsets, final_sync)?;
        }
        Ok(())
    })
    .await
}

/// Split tails as soon as no range waits for a connection. Any later, and what is left of a slow
/// range can be too short to split.
fn tails_can_split(unfinished: usize, most: usize, width: usize) -> bool {
    unfinished <= most.min(width)
}

/// Splitting puts more connections on a slow range than asking for it again does.
fn can_split(engine: &Engine, record: &Record, plan: &RangePlan) -> Result<bool> {
    Ok(plan.allow_redistribution
        && engine.can_redistribute_tails(&record.download.id, plan.limit)?)
}

async fn transfer_wave(
    engine: &Engine,
    record: &Record,
    stage: &Path,
    peers: &Arc<Peers>,
    checkpoint_file: &Arc<StdFile>,
    stop: &CancellationToken,
    plan: &mut RangePlan,
) -> Result<bool> {
    let started = tokio::time::Instant::now();
    let mut tail_check = started + Duration::from_millis(300);
    let skew_check = started + Duration::from_millis(400);
    let mut next_checkpoint = started + CHECKPOINT_INTERVAL;
    let mut next_sample = started + tuning::WINDOW;
    peers.gate.start_window(record.download.bytes_written);
    let mut workers = JoinSet::new();
    let mut request_stops = Vec::new();
    let wave_stop = stop.child_token();
    // Lowering the limit can leave more disjoint holes than available slots.
    // Keep every durable prefix and process the remaining ranges in batches.
    let slots = Arc::new(tokio::sync::Semaphore::new(plan.limit));
    let mut check_skew = plan.allow_redistribution
        && record.download.segments.len() >= 3
        && record
            .download
            .segments
            .iter()
            .all(|segment| segment.written == 0);
    let mut check_last = check_skew;
    let mut pace = Pace::new(record);
    let mut next_pace = started + pace::TICK;
    for (index, segment) in record.download.segments.iter().cloned().enumerate() {
        if segment.written >= segment.end - segment.start {
            continue;
        }
        let engine = engine.clone();
        let stage = stage.to_owned();
        let stop = wave_stop.clone();
        let request = Arc::new(RangeRequest::default());
        request_stops.push((index, Arc::clone(&request)));
        let id = record.download.id.clone();
        let reserve = record.remote.as_ref().map(|remote| remote.reserve_bytes);
        let peers = Arc::clone(peers);
        let slots = Arc::clone(&slots);
        workers.spawn(async move {
            let _slot = tokio::select! {
                biased;
                _ = stop.cancelled() => return Err(Error::Stopped),
                slot = slots.acquire() => slot.expect("range slots never close"),
            };
            let guard = reserve.map(|reserve| (stage.as_path(), reserve));
            let mut progress = Progress::new(&engine, &id, Some(index), segment.written, guard);
            loop {
                let file = open_stage(&stage, true, false, &stop).await?;
                let token = request.renew(&stop);
                let result =
                    transfer_range(&engine, &segment, &token, file, &mut progress, &peers).await;
                // Only this request was stopped. Continue from the last acknowledged write.
                if !matches!(result, Err(Error::Stopped)) || stop.is_cancelled() {
                    return result;
                }
            }
        });
    }
    let mut tail_check_workers = if plan.allow_redistribution {
        workers.len().min(plan.limit) / 2
    } else {
        0
    };
    let mut redistribute = false;
    let mut failure = None;
    while !workers.is_empty() {
        let idle_workers = tails_can_split(workers.len(), tail_check_workers, peers.gate.width())
            && failure.is_none()
            && !wave_stop.is_cancelled();
        let result = tokio::select! {
            biased;
            result = workers.join_next() => result,
            _ = plan.changes.changed(), if !wave_stop.is_cancelled() => {
                redistribute = true;
                wave_stop.cancel();
                continue;
            },
            _ = tokio::time::sleep_until(tail_check), if idle_workers => {
                if plan.movable {
                    let queue = engine.queue();
                    let run = &queue.running[&record.download.id];
                    if pace.nearly_done(&record.download.segments, &run.written) {
                        tail_check = tokio::time::Instant::now() + pace::TICK;
                        continue;
                    }
                }
                // Test again only when another worker finishes.
                tail_check_workers = workers.len() - 1;
                if !stop.is_cancelled() && engine.can_redistribute_tails(&record.download.id, plan.limit)? {
                    redistribute = true;
                    wave_stop.cancel();
                }
                continue;
            }
            _ = tokio::time::sleep_until(skew_check), if check_skew && !wave_stop.is_cancelled() => {
                check_skew = false;
                let width = peers.sessions.load(Ordering::Relaxed);
                if let Some(slow) = peers.retire_slow_session(engine, &record.download.id) {
                    check_last = false;
                    for (index, request) in &request_stops {
                        if index % width == slow {
                            request.cancel();
                        }
                    }
                } else if let Some(slow) = engine.outlying_range(&record.download.id)? {
                    if let Some((_, request)) = request_stops.iter().find(|(index, _)| *index == slow) {
                        check_last = false;
                        pace.restarted(slow);
                        if width > 1 {
                            // The new request must not return to the same slow connection.
                            peers.retired.store(slow % width, Ordering::Relaxed);
                        }
                        request.cancel();
                    }
                }
                continue;
            }
            // A short range cannot split. Give the last worker time to catch up before
            // reopening its unwritten suffix once through the same validated retry path.
            _ = tokio::time::sleep(Duration::from_millis(300)),
                if check_last && workers.len() == 1 && !wave_stop.is_cancelled() => {
                check_last = false;
                if peers.receiving() == 1 {
                    // If other sessions are idle, even a nearly finished range
                    // can move to a different connection for its single retry.
                    let width = peers.sessions.load(Ordering::Relaxed);
                    let switch = width > 1 && peers.retired.load(Ordering::Relaxed) == usize::MAX;
                    if let Some(slow) = engine.lagging_tail(&record.download.id, switch)? {
                        if can_split(engine, record, plan)? {
                            redistribute = true;
                            wave_stop.cancel();
                            continue;
                        }
                        pace.restarted(slow);
                        if let Some((_, request)) = request_stops.iter().find(|(index, _)| *index == slow) {
                            if switch {
                                peers.retired.store(slow % width, Ordering::Relaxed);
                            }
                            request.cancel();
                        }
                    }
                }
                continue;
            }
            // With connections to spare, a crawling range asks again on another one.
            _ = tokio::time::sleep_until(next_pace), if plan.movable && !wave_stop.is_cancelled() => {
                next_pace = tokio::time::Instant::now() + pace::TICK;
                let queue = engine.queue();
                if queue.settings.speed_limit_bytes_per_second.is_some() {
                    continue;
                }
                let run = &queue.running[&record.download.id];
                let width = peers.gate.width().min(record.download.segments.len());
                let spare = workers.len() < width;
                let slow = pace.lagging(&record.download.segments, &run.written, width, spare);
                drop(queue);
                if !slow.is_empty() && can_split(engine, record, plan)? {
                    redistribute = true;
                    wave_stop.cancel();
                    continue;
                }
                for (index, request) in request_stops.iter().filter(|(i, _)| slow.contains(i)) {
                    *peers.moves.lock().expect("moved ranges").entry(*index).or_default() += 1;
                    request.cancel();
                }
                continue;
            }
            _ = tokio::time::sleep_until(next_sample), if !wave_stop.is_cancelled() => {
                let queue = engine.queue();
                let run = &queue.running[&record.download.id];
                let retire = peers.gate.sample(engine, run.received,
                    peers.validator.length.saturating_sub(run.received), peers.receiving(),
                    queue.settings.speed_limit_bytes_per_second.is_some());
                // Only shed excess requests after a full, unthrottled trial.
                // Their workers rejoin the gate at the last written offset.
                if retire > 0 {
                    for (_, request) in request_stops.iter().rev().filter(|(i, _)| {
                        let segment = &record.download.segments[*i];
                        let written = run.written[*i];
                        written > segment.written && written < segment.end - segment.start
                    }).take(retire) {
                        request.cancel();
                    }
                }
                next_sample = tokio::time::Instant::now() + tuning::WINDOW;
                continue;
            }
            _ = tokio::time::sleep_until(next_checkpoint), if !wave_stop.is_cancelled() => {
                let sync_started = tokio::time::Instant::now();
                if let Err(error) = sync_ranges(engine, &record.download.id, checkpoint_file, false).await {
                    failure = Some(error);
                    wave_stop.cancel();
                }
                // Start the delay after the flush, so a busy volume does not get catch-up syncs.
                let delay = sync_started.elapsed().saturating_mul(4)
                    .clamp(CHECKPOINT_INTERVAL, MAX_CHECKPOINT_DELAY);
                next_checkpoint = tokio::time::Instant::now() + delay;
                continue;
            }
        };
        if let Some(result) = result {
            match result.unwrap_or(Err(Error::Worker)) {
                Ok(()) => {}
                Err(Error::Stopped) if redistribute => {}
                Err(error) => {
                    // A canceled sibling can report Stopped before the real
                    // disk, protocol or integrity error. Only interruptions
                    // should be eligible for automatic recovery.
                    let fatal = matches!(
                        error,
                        Error::InvalidRange | Error::UnsupportedEncoding | Error::InvalidDigest
                    );
                    let supersedes = failure.as_ref().is_none_or(|previous| {
                        matches!(previous, Error::Stopped)
                            || (previous.interrupted_network()
                                && !matches!(error, Error::Stopped)
                                && !error.interrupted_network())
                    });
                    if fatal || supersedes {
                        failure = Some(error);
                    }
                    wave_stop.cancel();
                }
            }
        }
    }
    if let Some(error) = failure {
        return Err(error);
    }
    if stop.is_cancelled() {
        return Err(Error::Stopped);
    }
    Ok(redistribute)
}

async fn transfer_range(
    engine: &Engine,
    segment: &Segment,
    stop: &CancellationToken,
    mut file: File,
    progress: &mut Progress<'_>,
    peers: &Peers,
) -> Result<()> {
    let url = Url::parse(&peers.validator.resource).map_err(|_| Error::InvalidUrl)?;
    file.seek(io::SeekFrom::Start(segment.start + progress.written))
        .await?;
    let file = Arc::new(file.into_std().await);
    let mut attempt = 0;

    loop {
        let slot = peers.gate.acquire(stop).await?;
        // Listen before asking, so a peer that ends while this request is refused still wakes it.
        let freed = peers.freed.notified();
        tokio::pin!(freed);
        freed.as_mut().enable();
        let ended = peers.ended();
        let written = progress.written;
        let gained = engine.gained(progress.id);
        let result = receive_range(engine, &url, segment, stop, &file, progress, peers).await;
        if let Err(error) = &result {
            peers.fallback(error);
        }
        // The server is refusing this range. If it is sending our others, it caps connections per
        // client: take the next slot one of ours frees instead of spending a retry, so the
        // download settles at whatever the server allows. Some servers refuse with 429 or 503;
        // others leave the extra connection unanswered or drop it before sending a byte.
        let refused = match &result {
            Err(Error::RetryStatus(429 | 503, _)) => connection_capped(peers, ended, stop).await?,
            Err(Error::Timeout | Error::Network) if !progress.accepted => {
                connection_capped(peers, ended, stop).await?
            }
            // An accepted request that ends without a byte only looks like a cap while the
            // other ranges move. Otherwise the server is in trouble, and the budget applies.
            Err(Error::Timeout | Error::Network) if progress.written == written => {
                engine.gained(progress.id) > gained
            }
            _ => false,
        };
        if let Err(error) = &result {
            if refused {
                peers.gate.refused(peers.receiving());
                drop(slot);
                if let Error::RetryStatus(_, Some(delay)) = error {
                    // A free slot cannot shorten the server's explicit delay.
                    // Waiting for a slot still doesn't consume the retry budget.
                    if retryable(error) {
                        wait_to_retry(0, error, stop).await?;
                    } else {
                        // Too long to hold up the file once every other range has finished.
                        let until = tokio::time::Instant::now() + *delay;
                        while peers.receiving() > 0 && tokio::time::Instant::now() < until {
                            tokio::select! {
                                biased;
                                _ = stop.cancelled() => return Err(Error::Stopped),
                                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                            }
                        }
                    }
                } else if peers.receiving() > 0 {
                    tokio::select! {
                        biased;
                        _ = stop.cancelled() => return Err(Error::Stopped),
                        _ = &mut freed => {}
                        _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                    }
                }
                continue;
            }
        }
        drop(slot);
        match result {
            // Another download got this connection; queue again from the last written byte.
            Err(Error::Yielded) => {}
            Err(error) if retryable(&error) => {
                // Some servers close every connection after a fixed size or time. Only count
                // the requests that delivered little or nothing.
                if progress.written - written >= crate::WORTHWHILE {
                    attempt = 0;
                }
                if attempt == RETRIES {
                    return Err(error);
                }
                wait_to_retry(attempt, &error, stop).await?;
                attempt += 1;
            }
            result => return result,
        }
    }
}

/// Whether a refused range is one too many for a server that caps connections per client, rather
/// than a server in trouble: some of our ranges are receiving, or one just let go of its slot.
/// A refusal can race the acceptance of its peers, so look once more after a short pause.
async fn connection_capped(peers: &Peers, ended: usize, stop: &CancellationToken) -> Result<bool> {
    if peers.receiving() > 0 || peers.ended() != ended {
        return Ok(true);
    }
    tokio::select! {
        biased;
        _ = stop.cancelled() => return Err(Error::Stopped),
        _ = tokio::time::sleep(Duration::from_millis(250)) => {}
    }
    Ok(peers.receiving() > 0 || peers.ended() != ended)
}

async fn receive_range(
    engine: &Engine,
    url: &Url,
    segment: &Segment,
    stop: &CancellationToken,
    file: &Arc<StdFile>,
    progress: &mut Progress<'_>,
    peers: &Peers,
) -> Result<()> {
    let start = segment.start + progress.written;
    let end = segment.end;
    let worker = Some(RangeWorker {
        id: progress.id,
        peers,
        segment: progress.segment.expect("range has a segment"),
    });
    progress.accepted = false;
    let mut response = get_range(engine, url, &peers.validator, start, end, worker, stop).await?;
    progress.accepted = true;
    let _receiving = Receiving::new(peers);
    progress
        .copy(
            &mut response.response,
            file,
            Some(end - start),
            stop,
            Some(&response.permits),
        )
        .await
}

async fn get_range(
    engine: &Engine,
    url: &Url,
    validator: &Validator,
    start: u64,
    end: u64,
    worker: Option<RangeWorker<'_>>,
    stop: &CancellationToken,
) -> Result<Limited> {
    let header = format!("bytes={start}-{}", end - 1);
    let response = get(
        engine,
        url,
        Some(header),
        Some(&validator.etag),
        worker,
        stop,
    )
    .await?;
    match response.response.status() {
        StatusCode::PARTIAL_CONTENT => {}
        StatusCode::OK => {
            if response.response.url().as_str() != validator.resource {
                return Err(Error::DifferentFile);
            }
            check_full_body(&response.response)?;
            if response.response.headers().contains_key(ETAG) {
                if strong_etag(&response.response).as_deref() != Some(&validator.etag) {
                    return Err(Error::InvalidRange);
                }
                // The server ignored If-Range but confirmed the same entity.
                // Preserve its claim for the subsequent whole-body request.
                remember_digests(engine, worker, &response.response, true)?;
            } else if response
                .response
                .content_length()
                .is_some_and(|length| length != validator.length)
            {
                return Err(Error::DifferentFile);
            }
            return Err(Error::RangeIgnored);
        }
        StatusCode::PRECONDITION_FAILED | StatusCode::RANGE_NOT_SATISFIABLE => {
            return Err(Error::InvalidRange);
        }
        _ => return Err(status_error(&response.response)),
    }
    check_encoding(&response.response)?;
    let changed_etag = strong_etag(&response.response).as_deref() != Some(&validator.etag);
    if response.response.url().as_str() != validator.resource
        || changed_etag
        || parse_content_range(&response.response)
            != Some(ContentRange {
                start,
                end,
                total: validator.length,
            })
        || response
            .response
            .content_length()
            .is_some_and(|length| length != end - start)
    {
        return Err(Error::InvalidRange);
    }
    remember_digests(
        engine,
        worker,
        &response.response,
        start == 0 && end == validator.length,
    )?;
    Ok(response)
}

fn remember_digests(
    engine: &Engine,
    worker: Option<RangeWorker<'_>>,
    response: &Response,
    full_body: bool,
) -> Result<()> {
    // Some origins advertise the checksum only on the data responses.
    let Some(worker) = worker else { return Ok(()) };
    let digests = Digests::from_headers(response.headers(), full_body)?;
    if digests.is_empty() {
        return Ok(());
    }
    let mut queue = engine.queue();
    let index = queue.index(worker.id)?;
    let current = &queue.records()[index].digests;
    let mut merged = current.clone();
    merged.merge(&digests)?;
    if &merged != current {
        engine.update(&mut queue, index, |record| record.digests = merged)?;
    }
    Ok(())
}

async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| Error::Worker)?
}

async fn read_chunk(
    response: &mut Response,
    stop: &CancellationToken,
) -> Result<Option<bytes::Bytes>> {
    tokio::select! {
        biased;
        _ = stop.cancelled() => Err(Error::Stopped),
        result = response.chunk() => result.map_err(network_error),
    }
}

async fn verify_probe_byte(response: &mut Response, stop: &CancellationToken) -> Result<()> {
    let mut received = 0;
    while let Some(chunk) = read_chunk(response, stop).await? {
        received += chunk.len();
        if received > 1 {
            return Err(Error::InvalidRange);
        }
    }
    if received != 1 {
        return Err(Error::IncompleteBody);
    }
    Ok(())
}

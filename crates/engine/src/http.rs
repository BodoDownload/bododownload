pub(crate) mod filename;
pub(super) mod preview;
#[cfg(test)]
mod session_tests;

use crate::integrity::Digests;
use crate::model::{Record, Validator};
use crate::store::{stage_path, sync_directory_async};
use crate::{Body, Control, Engine, Error, LinkProbe, Result, Segment};
use bytes::Bytes;
use reqwest::header::{
    ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_RANGE, ETAG, IF_RANGE, RANGE, RETRY_AFTER,
};
use reqwest::{Response, StatusCode, Url};
use std::fs::File as StdFile;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncSeekExt, BufReader};
use tokio::sync::Notify;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

const WRITE_BATCH_BYTES: usize = 256 * 1024;
#[cfg(unix)]
const WRITE_BATCH_SLICES: usize = 32;
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(4);
const MAX_CHECKPOINT_DELAY: Duration = Duration::from_secs(16);
const RETRIES: u32 = 3;
/// Bytes compared at each end of a saved range when a fresh link names the same entity.
const REPLACEMENT_SAMPLE: u64 = 64 * 1024;

/// Shared across the ranges of a file, including any redistributed suffixes.
struct Peers {
    validator: Validator,
    sessions: AtomicUsize,
    retired: AtomicUsize,
    receiving: AtomicUsize,
    /// How many ranges have stopped receiving so far.
    ended: AtomicUsize,
    freed: Notify,
}

impl Peers {
    fn new(validator: Validator, sessions: usize) -> Self {
        Self {
            validator,
            sessions: AtomicUsize::new(sessions),
            retired: AtomicUsize::new(usize::MAX),
            receiving: AtomicUsize::new(0),
            ended: AtomicUsize::new(0),
            freed: Notify::new(),
        }
    }

    fn session(&self, segment: usize) -> usize {
        let width = self.sessions.load(Ordering::Relaxed);
        let assigned = segment % width;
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

#[derive(Debug, PartialEq, Eq)]
struct ContentRange {
    start: u64,
    end: u64,
    total: u64,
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

pub(crate) async fn verify_replacement(
    engine: &Engine,
    url: &Url,
    previous: &Record,
    stop: &CancellationToken,
) -> Result<(Validator, Digests)> {
    let original = previous
        .validator
        .as_ref()
        .ok_or(Error::NoResumableProgress)?;
    let required = durable_stage_size(previous, original.length)?;
    let path = stage_path(previous);
    if inspect_stage(&path).await?.is_none() {
        return Err(Error::InvalidStage);
    }
    let stage = stage_options()
        .read(true)
        .open(path)
        .await
        .map_err(stage_read_error)?;
    let metadata = stage.metadata().await?;
    validate_stage_file(&metadata)?;
    if !(required..=original.length).contains(&metadata.len()) {
        return Err(Error::InvalidStage);
    }

    let Probe::Ranges(candidate, _, mut digests) =
        tokio::time::timeout(Duration::from_secs(10), probe(engine, url, stop, true))
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(replacement_error)?
    else {
        return Err(Error::ReplacementMismatch);
    };
    digests
        .merge(&previous.digests)
        .map_err(|_| Error::ReplacementMismatch)?;
    if &candidate == original {
        return Ok((candidate, digests));
    }
    if candidate.resource == original.resource || candidate.length != original.length {
        return Err(Error::ReplacementMismatch);
    }

    // Strong validators are scoped to a resource URL. Compare the durable bytes
    // directly when the fresh link resolves to a different resource.
    let final_url = Url::parse(&candidate.resource).map_err(|_| Error::InvalidUrl)?;
    let mut stage = BufReader::with_capacity(WRITE_BATCH_BYTES, stage);
    let mut buffer = vec![0; WRITE_BATCH_BYTES];
    // A renewed signature (same site and path, only the query changed) with the same strong
    // entity tag and length is the same file, the trust a plain resume gives an equal validator.
    // Both ends of every saved range are then enough. Any other new address compares it all.
    let same_entity = candidate.etag == original.etag
        && Url::parse(&original.resource)
            .is_ok_and(|url| url.origin() == final_url.origin() && url.path() == final_url.path());
    let mut checks = Vec::new();
    for segment in previous.download.segments.iter().filter(|s| s.written > 0) {
        let end = segment.start + segment.written;
        if same_entity && segment.written > 2 * REPLACEMENT_SAMPLE {
            checks.push((segment.start, segment.start + REPLACEMENT_SAMPLE));
            checks.push((end - REPLACEMENT_SAMPLE, end));
        } else {
            checks.push((segment.start, end));
        }
    }
    for (start, end) in checks {
        stage.seek(io::SeekFrom::Start(start)).await?;
        let mut response = get_range(engine, &final_url, &candidate, start, end, None, stop)
            .await
            .map_err(replacement_error)?;
        let headers = Digests::from_headers(
            response.response.headers(),
            start == 0 && end == candidate.length,
        )?;
        digests
            .merge(&headers)
            .map_err(|_| Error::ReplacementMismatch)?;
        let mut remaining = end - start;
        while let Some(chunk) = read_chunk(&mut response.response, stop).await? {
            remaining = remaining
                .checked_sub(chunk.len() as u64)
                .ok_or(Error::ReplacementMismatch)?;
            engine
                .wait_for_transfer_budget(chunk.len() as u64, stop)
                .await?;
            for bytes in chunk.chunks(buffer.len()) {
                let saved = &mut buffer[..bytes.len()];
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => return Err(Error::Stopped),
                    result = stage.read_exact(saved) => result.map_err(stage_read_error)?,
                };
                if saved != bytes {
                    return Err(Error::ReplacementMismatch);
                }
            }
        }
        if remaining != 0 {
            return Err(Error::IncompleteBody);
        }
    }
    Ok((candidate, digests))
}

pub(crate) async fn handoff_validator(engine: &Engine, url: &Url) -> Result<(Validator, Digests)> {
    let stop = CancellationToken::new();
    match tokio::time::timeout(Duration::from_secs(10), probe(engine, url, &stop, true))
        .await
        .map_err(|_| Error::Timeout)??
    {
        Probe::Ranges(validator, _, digests) => Ok((validator, digests)),
        Probe::Sequential(_) => Err(Error::ReplacementMismatch),
    }
}

fn durable_stage_size(record: &Record, length: u64) -> Result<u64> {
    checkpoint_size(
        &record.download.segments,
        record.download.bytes_written,
        length,
    )
}

pub(crate) fn checkpoint_size(segments: &[Segment], expected: u64, length: u64) -> Result<u64> {
    if segments.len() > crate::model::MAX_STORED_SEGMENTS {
        return Err(Error::InvalidStage);
    }
    let mut previous_end = 0;
    let mut required = 0;
    let mut written = 0;
    for segment in segments {
        if segment.start != previous_end
            || segment.start >= segment.end
            || segment.end > length
            || segment.written > segment.end - segment.start
        {
            return Err(Error::InvalidStage);
        }
        previous_end = segment.end;
        if segment.written > 0 {
            written += segment.written;
            required = segment.start + segment.written;
        }
    }
    if previous_end != length || written != expected {
        return Err(Error::InvalidStage);
    }
    if written == 0 {
        return Err(Error::NoResumableProgress);
    }
    Ok(required)
}

pub(crate) fn has_reusable_stage(record: &Record) -> bool {
    let Some(validator) = &record.validator else {
        return false;
    };
    let Ok(required) = durable_stage_size(record, validator.length) else {
        return false;
    };
    std::fs::symlink_metadata(stage_path(record)).is_ok_and(|metadata| {
        validate_stage_file(&metadata).is_ok()
            && (required..=validator.length).contains(&metadata.len())
    })
}

fn stage_read_error(error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof => Error::InvalidStage,
        _ => error.into(),
    }
}

fn replacement_error(error: Error) -> Error {
    match error {
        Error::InvalidRange | Error::RangeIgnored | Error::UnsupportedEncoding => {
            Error::ReplacementMismatch
        }
        _ => error,
    }
}

pub(crate) async fn run(engine: &Engine, previous: &Record, control: &Control) -> Result<()> {
    let url = Url::parse(&previous.download.url).map_err(|_| Error::InvalidUrl)?;
    if let Some(preview) = preview::take(engine, previous) {
        if inspect_stage(&stage_path(previous)).await?.is_none() {
            match run_with_probe(engine, previous, control, &url, preview).await {
                // Conditional requests still validate the entity. If the preview
                // went stale, all writers have settled. Start again from scratch.
                Err(Error::InvalidRange | Error::RangeIgnored | Error::UnsupportedEncoding)
                    if !control.stop.is_cancelled() => {}
                result => return result,
            }
        }
    }
    let probe = probe(engine, &url, &control.stop, previous.preserve_on_resume)
        .await
        .map_err(|error| {
            if previous.preserve_on_resume {
                replacement_error(error)
            } else {
                error
            }
        })?;
    let result = run_with_probe(engine, previous, control, &url, probe).await;
    if previous.preserve_on_resume {
        return result.map_err(replacement_error);
    }
    if matches!(result, Err(Error::RangeIgnored)) {
        // Every range writer has settled. Request a fresh body and reset the stage before writing it.
        return transfer_sequential(
            engine,
            &previous.download.id,
            &url,
            &stage_path(previous),
            None,
            control,
        )
        .await;
    }
    result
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
            return transfer_sequential(engine, id, url, &stage, Some(*response), control).await;
        }
    };
    let old_stage = inspect_stage(&stage).await?;
    let preserve = if previous.preserve_on_resume {
        if previous.validator.as_ref() != Some(&validator) {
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
        previous.validator.as_ref() == Some(&validator)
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
    // The coverage journal, rather than the staging file's size, tracks completed ranges.
    if record.remote.is_none() && file.metadata().await?.len() != validator.length {
        file.set_len(validator.length).await?;
    }
    let checkpoint_file = Arc::new(file.into_std().await);
    let sessions = session_count(
        protocol,
        validator
            .length
            .saturating_sub(record.download.bytes_written),
        record.requested_connections,
        record.remote.is_some() || engine.settings().speed_limit_bytes_per_second.is_some(),
    );
    transfer_ranges(
        engine,
        &record,
        &stage,
        Arc::new(Peers::new(validator, sessions)),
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
            on_disk(move || Ok(file.sync_all()?)).await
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

async fn transfer_ranges(
    engine: &Engine,
    record: &Record,
    stage: &Path,
    peers: Arc<Peers>,
    checkpoint_file: &Arc<StdFile>,
    stop: &CancellationToken,
) -> Result<()> {
    let resumed_tail = if record.requested_connections > 1
        && record.download.bytes_written > 0
        && engine.can_redistribute_tails(&record.download.id, false)?
    {
        // These offsets are already durable, so the old range need not start a writer.
        Some(engine.redistribute_tails(&record.download.id, stop)?)
    } else {
        None
    };
    let record = resumed_tail.as_ref().unwrap_or(record);
    let first = transfer_wave(
        engine,
        record,
        stage,
        &peers,
        checkpoint_file,
        stop,
        resumed_tail.is_none(),
    )
    .await;
    settle_wave(engine, &record.download.id, checkpoint_file, &first).await?;
    if first? {
        // Every old writer has settled. Split only the suffix beyond its durable prefix.
        let updated = engine.redistribute_tails(&record.download.id, stop)?;
        let last = transfer_wave(
            engine,
            &updated,
            stage,
            &peers,
            checkpoint_file,
            stop,
            false,
        )
        .await;
        settle_wave(engine, &record.download.id, checkpoint_file, &last).await?;
        last?;
    }
    Ok(())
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

async fn transfer_wave(
    engine: &Engine,
    record: &Record,
    stage: &Path,
    peers: &Arc<Peers>,
    checkpoint_file: &Arc<StdFile>,
    stop: &CancellationToken,
    allow_redistribution: bool,
) -> Result<bool> {
    let started = tokio::time::Instant::now();
    let tail_check = started + Duration::from_millis(300);
    let skew_check = started + Duration::from_millis(400);
    let mut next_checkpoint = started + CHECKPOINT_INTERVAL;
    let mut workers = JoinSet::new();
    let mut request_stops = Vec::new();
    let wave_stop = stop.child_token();
    let mut check_skew = allow_redistribution
        && record.download.segments.len() >= 3
        && record
            .download
            .segments
            .iter()
            .all(|segment| segment.written == 0);
    let mut check_last = check_skew;
    for (index, segment) in record.download.segments.iter().cloned().enumerate() {
        if segment.written >= segment.end - segment.start {
            continue;
        }
        let engine = engine.clone();
        let stage = stage.to_owned();
        let stop = wave_stop.clone();
        let first_request = stop.child_token();
        request_stops.push((index, first_request.clone()));
        let id = record.download.id.clone();
        let reserve = record.remote.as_ref().map(|remote| remote.reserve_bytes);
        let peers = Arc::clone(peers);
        workers.spawn(async move {
            let file = open_stage(&stage, true, false, &stop).await?;
            let guard = reserve.map(|reserve| (stage.as_path(), reserve));
            let mut progress = Progress::new(&engine, &id, Some(index), segment.written, guard);
            let result = transfer_range(
                &engine,
                &segment,
                &first_request,
                file,
                &mut progress,
                &peers,
            )
            .await;
            if matches!(result, Err(Error::Stopped)) && !stop.is_cancelled() {
                // The first response is gone. Continue on a fresh request from the last acknowledged write.
                let file = open_stage(&stage, true, false, &stop).await?;
                return transfer_range(&engine, &segment, &stop, file, &mut progress, &peers).await;
            }
            result
        });
    }
    let mut tail_check_workers = if allow_redistribution {
        workers.len() / 2
    } else {
        0
    };
    let mut redistribute = false;
    let mut failure = None;
    while !workers.is_empty() {
        let idle_workers =
            workers.len() <= tail_check_workers && failure.is_none() && !wave_stop.is_cancelled();
        let result = tokio::select! {
            biased;
            result = workers.join_next() => result,
            _ = tokio::time::sleep_until(tail_check), if idle_workers => {
                // Test again only when another worker finishes.
                tail_check_workers = workers.len() - 1;
                if !stop.is_cancelled() && engine.can_redistribute_tails(&record.download.id, true)? {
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
        // Listen before asking, so a peer that ends while this request is refused still wakes it.
        let freed = peers.freed.notified();
        tokio::pin!(freed);
        freed.as_mut().enable();
        let ended = peers.ended();
        let written = progress.written;
        let result = receive_range(engine, &url, segment, stop, &file, progress, peers).await;
        if let Err(error) = &result {
            peers.fallback(error);
        }
        // The server is refusing this range. If it is sending our others, it caps connections per
        // client: take the next slot one of ours frees instead of spending a retry, so the
        // download settles at whatever the server allows. Some servers refuse with 429 or 503;
        // others leave the extra connection unanswered or drop it before sending a byte.
        let refused = match &result {
            Err(error @ Error::RetryStatus(429 | 503, _)) => retryable(error),
            Err(Error::Timeout | Error::Network) => progress.written == written,
            _ => false,
        };
        if let Err(error) = &result {
            if refused && connection_capped(peers, ended, stop).await? {
                if matches!(error, Error::RetryStatus(_, Some(_))) {
                    // A free slot cannot shorten the server's explicit delay.
                    // Waiting for a slot still doesn't consume the retry budget.
                    wait_to_retry(0, error, stop).await?;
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
        match result {
            // Another download got this connection; queue again from the last written byte.
            Err(Error::Yielded) => {}
            Err(error) if retryable(&error) && attempt < RETRIES => {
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
    let mut response = get_range(engine, url, &peers.validator, start, end, worker, stop).await?;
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
            check_full_body(&response.response)?;
            if response.response.url().as_str() != validator.resource {
                return Err(Error::InvalidRange);
            }
            if response.response.headers().contains_key(ETAG) {
                if strong_etag(&response.response).as_deref() != Some(&validator.etag) {
                    return Err(Error::InvalidRange);
                }
                // The server ignored If-Range but confirmed the same entity.
                // Preserve its claim for the subsequent whole-body request.
                remember_digests(engine, worker, &response.response, true)?;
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

struct Progress<'a> {
    engine: &'a Engine,
    id: &'a str,
    segment: Option<usize>,
    written: u64,
    guard: Option<(&'a Path, u64)>,
}

impl<'a> Progress<'a> {
    fn new(
        engine: &'a Engine,
        id: &'a str,
        segment: Option<usize>,
        written: u64,
        guard: Option<(&'a Path, u64)>,
    ) -> Self {
        Self {
            engine,
            id,
            segment,
            written,
            guard,
        }
    }

    async fn copy(
        &mut self,
        response: &mut Response,
        file: &Arc<StdFile>,
        expected: Option<u64>,
        stop: &CancellationToken,
        permits: Option<&crate::Permits>,
    ) -> Result<()> {
        let mut received = 0_u64;
        let mut batch = WriteBatch::new();
        while let Some(mut chunk) = read_chunk(response, stop).await? {
            received = received
                .checked_add(chunk.len() as u64)
                .ok_or(Error::InvalidRange)?;
            if expected.is_some_and(|expected| received > expected) {
                return Err(Error::InvalidRange);
            }
            self.engine
                .wait_for_transfer_budget(chunk.len() as u64, stop)
                .await?;
            while !chunk.is_empty() {
                batch.push_from(&mut chunk);
                // Keep the last bounded batch until clean EOF validates message framing.
                if batch.is_full() && (!chunk.is_empty() || expected != Some(received)) {
                    batch = self.write(file, batch).await?;
                }
            }
            if expected != Some(received) && permits.is_some_and(crate::Permits::should_yield) {
                if batch.len > 0 {
                    self.write(file, batch).await?;
                }
                return Err(Error::Yielded);
            }
        }
        if expected.is_some_and(|expected| received != expected) {
            return Err(Error::IncompleteBody);
        }
        if batch.len > 0 {
            self.write(file, batch).await?;
        }
        Ok(())
    }

    async fn write(&mut self, file: &Arc<StdFile>, mut batch: WriteBatch) -> Result<WriteBatch> {
        let file = Arc::clone(file);
        let bytes = batch.len as u64;
        let write = move || {
            batch.write_all(&mut &*file)?;
            batch.clear();
            Ok(batch)
        };
        batch = if let Some((stage, reserve)) = self.guard {
            let engine = self.engine.clone();
            let stage = stage.to_owned();
            on_disk(move || engine.write_remote(&stage, reserve, bytes, write)).await?
        } else {
            on_disk(write).await?
        };
        self.written += bytes;
        self.engine.report(self.id, self.segment, bytes);
        Ok(batch)
    }
}

struct WriteBatch {
    #[cfg(unix)]
    chunks: Vec<Bytes>,
    #[cfg(not(unix))]
    buffer: ContiguousBuffer,
    len: usize,
}

impl WriteBatch {
    fn new() -> Self {
        Self {
            #[cfg(unix)]
            chunks: Vec::with_capacity(WRITE_BATCH_SLICES),
            #[cfg(not(unix))]
            buffer: ContiguousBuffer::default(),
            len: 0,
        }
    }

    fn push_from(&mut self, input: &mut Bytes) {
        debug_assert!(!self.is_full());
        let len = (WRITE_BATCH_BYTES - self.len).min(input.len());
        let bytes = input.split_to(len);
        #[cfg(unix)]
        self.chunks.push(bytes);
        #[cfg(not(unix))]
        self.buffer.push(bytes);
        self.len += len;
    }

    fn is_full(&self) -> bool {
        if self.len == WRITE_BATCH_BYTES {
            return true;
        }
        #[cfg(unix)]
        return self.chunks.len() == WRITE_BATCH_SLICES;
        #[cfg(not(unix))]
        false
    }

    #[cfg(unix)]
    fn write_all(&self, file: &mut impl Write) -> io::Result<()> {
        use std::io::IoSlice;

        let mut slices = [IoSlice::new(&[]); WRITE_BATCH_SLICES];
        for (slice, chunk) in slices.iter_mut().zip(&self.chunks) {
            *slice = IoSlice::new(chunk);
        }
        let mut remaining = &mut slices[..self.chunks.len()];
        while !remaining.is_empty() {
            match file.write_vectored(remaining) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(written) => IoSlice::advance_slices(&mut remaining, written),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    #[cfg(not(unix))]
    fn write_all(&self, file: &mut impl Write) -> io::Result<()> {
        file.write_all(self.buffer.as_slice())
    }

    fn clear(&mut self) {
        #[cfg(unix)]
        self.chunks.clear();
        #[cfg(not(unix))]
        self.buffer.clear();
        self.len = 0;
    }
}

// Windows std file I/O writes only the first slice of a vectored write.
// Keep a single write per batch, even when the network reads are fragmented.
#[cfg(any(not(unix), test))]
#[derive(Default)]
struct ContiguousBuffer {
    scratch: Vec<u8>,
    direct: Option<Bytes>,
}

#[cfg(any(not(unix), test))]
impl ContiguousBuffer {
    fn push(&mut self, bytes: Bytes) {
        if bytes.len() == WRITE_BATCH_BYTES {
            // A full chunk already occupies the entire batch. Move it to the writer.
            debug_assert!(self.scratch.is_empty());
            self.direct = Some(bytes);
        } else {
            // Uneven reads can otherwise double the allocation just short of the limit.
            if self.scratch.is_empty() {
                self.scratch.reserve_exact(WRITE_BATCH_BYTES);
            }
            self.scratch.extend_from_slice(&bytes);
        }
    }

    fn as_slice(&self) -> &[u8] {
        self.direct.as_deref().unwrap_or(&self.scratch)
    }

    fn clear(&mut self) {
        self.direct = None;
        self.scratch.clear();
    }
}

#[test]
fn contiguous_batches_reuse_scratch_and_forward_whole_chunks() {
    let mut buffer = ContiguousBuffer::default();
    let full = Bytes::from(vec![1; WRITE_BATCH_BYTES]);
    let data = full.as_ptr();
    buffer.push(full);
    assert_eq!(buffer.as_slice().as_ptr(), data);
    assert_eq!(buffer.scratch.capacity(), 0);
    buffer.clear();

    buffer.push(Bytes::from(vec![2; WRITE_BATCH_BYTES - 1]));
    let scratch = buffer.scratch.as_ptr();
    buffer.push(Bytes::from_static(&[3]));
    assert_eq!(buffer.as_slice().as_ptr(), scratch);
    assert_eq!(buffer.as_slice().len(), WRITE_BATCH_BYTES);
    assert_eq!(&buffer.as_slice()[WRITE_BATCH_BYTES - 2..], &[2, 3]);
    buffer.clear();

    buffer.push(Bytes::from(vec![4; WRITE_BATCH_BYTES]));
    assert_eq!(buffer.as_slice()[0], 4);
    buffer.clear();
    buffer.push(Bytes::from_static(b"end"));
    assert_eq!(buffer.as_slice(), b"end");
    assert_eq!(buffer.as_slice().as_ptr(), scratch);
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

fn parse_content_range(response: &Response) -> Option<ContentRange> {
    let values = response.headers().get_all(CONTENT_RANGE);
    let mut headers = values.iter();
    let value = headers.next()?.to_str().ok()?;
    if headers.next().is_some() {
        return None;
    }
    parse_range(value)
}

fn parse_range(value: &str) -> Option<ContentRange> {
    let (unit, value) = value.trim().split_once(' ')?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (extent, total) = value.split_once('/')?;
    let (start, end) = extent.split_once('-')?;
    let start = parse_decimal(start)?;
    let end = parse_decimal(end)?.checked_add(1)?;
    let total = parse_decimal(total)?;
    (start < end && end <= total).then_some(ContentRange { start, end, total })
}

fn parse_decimal(value: &str) -> Option<u64> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn strong_etag(response: &Response) -> Option<String> {
    let values = response.headers().get_all(ETAG);
    let mut headers = values.iter();
    let value = headers.next()?.to_str().ok()?;
    if headers.next().is_some()
        || value.len() < 2
        || !value.starts_with('"')
        || !value.ends_with('"')
        || value.as_bytes()[1..value.len() - 1].contains(&b'"')
    {
        return None;
    }
    Some(value.to_owned())
}

fn check_full_body(response: &Response) -> Result<()> {
    // A broken origin may label a one-byte probe response 200 instead
    // of 206. Never publish its Content-Length as the whole file.
    if response.headers().contains_key(CONTENT_RANGE) {
        return Err(Error::InvalidRange);
    }
    check_encoding(response)
}

fn check_encoding(response: &Response) -> Result<()> {
    if response
        .headers()
        .get_all(CONTENT_ENCODING)
        .iter()
        .all(|value| {
            value
                .to_str()
                .is_ok_and(|value| value.trim().eq_ignore_ascii_case("identity"))
        })
    {
        Ok(())
    } else {
        Err(Error::UnsupportedEncoding)
    }
}

fn network_error(error: reqwest::Error) -> Error {
    if error.is_redirect() || error.is_builder() {
        Error::InvalidUrl
    } else if error.is_timeout() {
        Error::Timeout
    } else {
        Error::Network
    }
}

fn status_error(response: &Response) -> Error {
    let status = response.status().as_u16();
    if matches!(status, 408 | 429 | 500 | 502 | 503 | 504) {
        let delay = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|header| header.to_str().ok())
            .and_then(|value| {
                parse_decimal(value).map(Duration::from_secs).or_else(|| {
                    let until = httpdate::parse_http_date(value).ok()?;
                    Some(until.duration_since(SystemTime::now()).unwrap_or_default())
                })
            });
        Error::RetryStatus(status, delay)
    } else {
        Error::HttpStatus(status)
    }
}

fn retryable(error: &Error) -> bool {
    error.interrupted_network()
        || matches!(error, Error::RetryStatus(_, delay) if delay.is_none_or(|delay| delay <= Duration::from_secs(60)))
}

async fn wait_to_retry(attempt: u32, error: &Error, stop: &CancellationToken) -> Result<()> {
    let backoff = Duration::from_millis(500 * (1 << attempt));
    let delay = if let Error::RetryStatus(_, Some(retry_after)) = error {
        backoff.max(*retry_after)
    } else {
        backoff
    };
    tokio::select! {
        biased;
        _ = stop.cancelled() => Err(Error::Stopped),
        _ = tokio::time::sleep(delay) => Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::IoSlice;

    #[derive(Default)]
    struct ShortWriter {
        bytes: Vec<u8>,
        interrupted: bool,
    }

    impl Write for ShortWriter {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
            unreachable!("the Unix batch should write slices together")
        }

        fn write_vectored(&mut self, slices: &[IoSlice<'_>]) -> io::Result<usize> {
            if !self.interrupted {
                self.interrupted = true;
                return Err(io::ErrorKind::Interrupted.into());
            }
            let start = self.bytes.len();
            let mut available = 5;
            for slice in slices {
                let take = slice.len().min(available);
                self.bytes.extend_from_slice(&slice[..take]);
                available -= take;
                if available == 0 {
                    break;
                }
            }
            Ok(self.bytes.len() - start)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn vectored_batch_retries_interruption_and_advances_over_short_writes() {
        let mut batch = WriteBatch::new();
        for chunk in [b"abc".as_slice(), b"defghi", b"jklmnop"] {
            batch.push_from(&mut Bytes::from_static(chunk));
        }
        let mut writer = ShortWriter::default();
        batch.write_all(&mut writer).unwrap();
        assert!(writer.interrupted);
        assert_eq!(writer.bytes, b"abcdefghijklmnop");
    }
}

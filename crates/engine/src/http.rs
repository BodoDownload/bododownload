use crate::model::{Record, Validator};
use crate::store::{stage_path, sync_directory};
use crate::{Control, Engine, Error, Result, Segment};
use bytes::Bytes;
use reqwest::header::{
    ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_RANGE, ETAG, IF_RANGE, RANGE, RETRY_AFTER,
};
use reqwest::{Response, StatusCode, Url};
use std::fs::File as StdFile;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::fs::{File, OpenOptions};
use tokio::io::AsyncSeekExt;
use tokio::sync::OwnedSemaphorePermit;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

const WRITE_BATCH_BYTES: usize = 256 * 1024;
#[cfg(unix)]
const WRITE_BATCH_SLICES: usize = 32;
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(4);
const MAX_CHECKPOINT_DELAY: Duration = Duration::from_secs(16);
const RETRIES: u32 = 3;

struct Limited {
    response: Response,
    _permits: (OwnedSemaphorePermit, OwnedSemaphorePermit),
    _active: Option<ActiveStream>,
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
    Ranges(Validator),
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
    let response = &limited.response;
    match response.status() {
        StatusCode::OK => {
            check_encoding(response)?;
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
    let url = Url::parse(&previous.download.url).map_err(|_| Error::InvalidUrl)?;
    let probe = probe(engine, &url, &control.stop).await?;
    let stage = stage_path(previous);
    let id = &previous.download.id;
    let validator = match probe {
        Probe::Ranges(validator) => validator,
        Probe::Sequential(response) => {
            return transfer_sequential(engine, id, &url, &stage, Some(*response), control).await;
        }
    };
    let old_stage = inspect_stage(&stage).await?;
    let required = previous
        .download
        .segments
        .iter()
        .filter(|segment| segment.written > 0)
        .map(|segment| segment.start + segment.written)
        .max()
        .unwrap_or(0);
    let preserve = previous.validator.as_ref() == Some(&validator)
        && old_stage.is_some_and(|size| size >= required);
    let record = engine.prepare_transfer(
        id,
        control,
        Some(validator.clone()),
        Some(validator.length),
        preserve,
    )?;

    // Set the persisted generation before creating or truncating its staging file.
    let file = open_stage(&stage, old_stage.is_some(), !preserve).await?;
    // The coverage journal, rather than the staging file's size, tracks completed ranges.
    if record.remote.is_none() && file.metadata().await?.len() != validator.length {
        file.set_len(validator.length).await?;
    }
    let checkpoint_file = Arc::new(file.into_std().await);
    let result = transfer_ranges(
        engine,
        &record,
        &stage,
        &validator,
        &checkpoint_file,
        &control.stop,
    )
    .await;
    drop(checkpoint_file);
    if matches!(result, Err(Error::RangeIgnored)) {
        // Every range writer has settled. Request a fresh body and reset the stage before writing it.
        return transfer_sequential(engine, id, &url, &stage, None, control).await;
    }
    result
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
            let record = engine.prepare_transfer(id, control, None, length, false)?;
            let file = open_stage(stage, stage_exists, true).await?;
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

async fn open_stage(path: &Path, exists: bool, truncate: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(!exists);
    #[cfg(unix)]
    {
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).await?;
    let metadata = file.metadata().await?;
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
    if truncate {
        file.set_len(0).await?;
    }
    if !exists {
        sync_directory(path.parent().expect("staging file has a parent"))?;
    }
    Ok(file)
}

async fn probe(engine: &Engine, url: &Url, stop: &CancellationToken) -> Result<Probe> {
    let mut attempt = 0;
    loop {
        match probe_once(engine, url, stop).await {
            Err(error) if attempt < RETRIES && retryable(&error) => {
                wait_to_retry(attempt, &error, stop).await?;
                attempt += 1;
            }
            result => return result,
        }
    }
}

async fn probe_once(engine: &Engine, url: &Url, stop: &CancellationToken) -> Result<Probe> {
    let mut response = get(engine, url, Some("bytes=0-0".into()), None, None, stop).await?;
    match response.response.status() {
        StatusCode::OK => {
            check_encoding(&response.response)?;
            Ok(Probe::Sequential(Box::new(response)))
        }
        StatusCode::PARTIAL_CONTENT => {
            check_encoding(&response.response)?;
            let range = parse_content_range(&response.response).ok_or(Error::InvalidRange)?;
            if range.start != 0 || range.end != 1 {
                return Err(Error::InvalidRange);
            }
            if let Some(etag) = strong_etag(&response.response) {
                let mut received = 0;
                while let Some(chunk) = read_chunk(&mut response.response, stop).await? {
                    received += chunk.len();
                    if received > 1 {
                        return Err(Error::InvalidRange);
                    }
                }
                if received != 1 {
                    return Err(Error::IncompleteBody);
                }
                return Ok(Probe::Ranges(Validator {
                    resource: response.response.url().to_string(),
                    etag,
                    length: range.total,
                }));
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
    check_encoding(&response.response)?;
    Ok(response)
}

async fn get(
    engine: &Engine,
    url: &Url,
    range: Option<String>,
    etag: Option<&str>,
    id: Option<&str>,
    stop: &CancellationToken,
) -> Result<Limited> {
    let permits = engine.stream_permits(url, stop).await?;
    let active = id.map(|id| ActiveStream::new(engine, id));
    let mut request = engine
        .inner
        .client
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
    Ok(Limited {
        response,
        _permits: permits,
        _active: active,
    })
}

async fn transfer_ranges(
    engine: &Engine,
    record: &Record,
    stage: &Path,
    validator: &Validator,
    checkpoint_file: &Arc<StdFile>,
    stop: &CancellationToken,
) -> Result<()> {
    let resumed_tail = if record.requested_connections > 1
        && record.download.bytes_written > 0
        && engine.has_large_tail(&record.download.id)?
    {
        // These offsets are already durable, so the old range need not start a writer.
        Some(engine.redistribute_tail(&record.download.id, stop)?)
    } else {
        None
    };
    let record = resumed_tail.as_ref().unwrap_or(record);
    let first = transfer_wave(
        engine,
        record,
        stage,
        validator,
        checkpoint_file,
        stop,
        resumed_tail.is_none(),
    )
    .await;
    settle_wave(engine, &record.download.id, checkpoint_file, &first).await?;
    if first? {
        // Every old writer has settled. Split only the suffix beyond its durable prefix.
        let updated = engine.redistribute_tail(&record.download.id, stop)?;
        let last = transfer_wave(
            engine,
            &updated,
            stage,
            validator,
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
            engine.checkpoint_ranges(&id, offsets)?;
        }
        Ok(())
    })
    .await
}

async fn transfer_wave(
    engine: &Engine,
    record: &Record,
    stage: &Path,
    validator: &Validator,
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
    for (index, segment) in record.download.segments.iter().cloned().enumerate() {
        if segment.written >= segment.end - segment.start {
            continue;
        }
        let engine = engine.clone();
        let stage = stage.to_owned();
        let validator = validator.clone();
        let stop = wave_stop.clone();
        let first_request = stop.child_token();
        request_stops.push((index, first_request.clone()));
        let id = record.download.id.clone();
        let reserve = record.remote.as_ref().map(|remote| remote.reserve_bytes);
        workers.spawn(async move {
            let file = open_stage(&stage, true, false).await?;
            let guard = reserve.map(|reserve| (stage.as_path(), reserve));
            let mut progress = Progress::new(&engine, &id, Some(index), segment.written, guard);
            let result = transfer_range(
                &engine,
                &validator,
                &segment,
                &first_request,
                file,
                &mut progress,
            )
            .await;
            if matches!(result, Err(Error::Stopped)) && !stop.is_cancelled() {
                // The first response is gone. Continue on a fresh request from the last acknowledged write.
                let file = open_stage(&stage, true, false).await?;
                return transfer_range(&engine, &validator, &segment, &stop, file, &mut progress)
                    .await;
            }
            result
        });
    }
    let mut check_tail = allow_redistribution && workers.len() > 1;
    let mut redistribute = false;
    let mut failure = None;
    while !workers.is_empty() {
        let only_tail = check_tail && workers.len() == 1 && failure.is_none();
        let result = tokio::select! {
            biased;
            result = workers.join_next() => result,
            _ = tokio::time::sleep_until(tail_check), if only_tail => {
                check_tail = false;
                if !stop.is_cancelled() && engine.has_large_tail(&record.download.id)? {
                    redistribute = true;
                    wave_stop.cancel();
                }
                continue;
            }
            _ = tokio::time::sleep_until(skew_check), if check_skew && !wave_stop.is_cancelled() => {
                check_skew = false;
                if let Some(slow) = engine.outlying_range(&record.download.id)? {
                    if let Some((_, request)) = request_stops.iter().find(|(index, _)| *index == slow) {
                        request.cancel();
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
                    let fatal = matches!(error, Error::InvalidRange | Error::UnsupportedEncoding);
                    if fatal || failure.is_none() {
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
    validator: &Validator,
    segment: &Segment,
    stop: &CancellationToken,
    mut file: File,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let url = Url::parse(&validator.resource).map_err(|_| Error::InvalidUrl)?;
    file.seek(io::SeekFrom::Start(segment.start + progress.written))
        .await?;
    let file = Arc::new(file.into_std().await);
    let mut attempt = 0;

    loop {
        let result = receive_range(engine, &url, validator, segment, stop, &file, progress).await;
        match result {
            Err(error) if retryable(&error) && attempt < RETRIES => {
                wait_to_retry(attempt, &error, stop).await?;
                attempt += 1;
            }
            result => return result,
        }
    }
}

async fn receive_range(
    engine: &Engine,
    url: &Url,
    validator: &Validator,
    segment: &Segment,
    stop: &CancellationToken,
    file: &Arc<StdFile>,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let start = segment.start + progress.written;
    let end = segment.end;
    let header = format!("bytes={start}-{}", end - 1);
    let mut response = get(
        engine,
        url,
        Some(header),
        Some(&validator.etag),
        Some(progress.id),
        stop,
    )
    .await?;
    match response.response.status() {
        StatusCode::PARTIAL_CONTENT => {}
        StatusCode::OK => {
            check_encoding(&response.response)?;
            if response.response.url().as_str() != validator.resource
                || (response.response.headers().contains_key(ETAG)
                    && strong_etag(&response.response).as_deref() != Some(&validator.etag))
            {
                return Err(Error::InvalidRange);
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
    progress
        .copy(&mut response.response, file, Some(end - start), stop)
        .await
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
            while !chunk.is_empty() {
                batch.push_from(&mut chunk);
                // Keep the last bounded batch until clean EOF validates message framing.
                if batch.is_full() && (!chunk.is_empty() || expected != Some(received)) {
                    batch = self.write(file, batch).await?;
                }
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
    buffer: Vec<u8>,
    len: usize,
}

impl WriteBatch {
    fn new() -> Self {
        Self {
            #[cfg(unix)]
            chunks: Vec::with_capacity(WRITE_BATCH_SLICES),
            #[cfg(not(unix))]
            buffer: Vec::new(),
            len: 0,
        }
    }

    fn push_from(&mut self, input: &mut Bytes) {
        debug_assert!(!self.is_full());
        let len = (WRITE_BATCH_BYTES - self.len).min(input.len());
        let bytes = input.split_to(len);
        #[cfg(unix)]
        self.chunks.push(bytes);
        // Windows std file I/O handles only the first slice in write_vectored.
        #[cfg(not(unix))]
        self.buffer.extend_from_slice(&bytes);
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
        file.write_all(&self.buffer)
    }

    fn clear(&mut self) {
        #[cfg(unix)]
        self.chunks.clear();
        #[cfg(not(unix))]
        self.buffer.clear();
        self.len = 0;
    }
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
    if error.is_timeout() {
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
    matches!(
        error,
        Error::Network | Error::Timeout | Error::IncompleteBody | Error::RetryStatus(..)
    ) && !matches!(error, Error::RetryStatus(_, Some(delay)) if *delay > Duration::from_secs(60))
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

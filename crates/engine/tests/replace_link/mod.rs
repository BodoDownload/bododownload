use super::{observe, reopen, AddRequest, Download, DownloadState, Engine, Error, MIB};
use bododownload_engine::DownloadErrorCode;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

const SIZE: usize = 8 * MIB;
const PREFIX: usize = MIB;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum ResponseMode {
    #[default]
    Normal,
    ChangeSavedByte,
    IgnoreConditionalRange,
    ChangeFinalValidator,
    WeakReplacementValidator,
}

struct Origin {
    base: String,
    state: Arc<OriginState>,
    listener: JoinHandle<()>,
}

#[derive(Clone, Debug)]
struct Request {
    target: String,
    range: Option<(usize, usize)>,
    conditional: bool,
}

struct OriginState {
    bytes: Vec<u8>,
    expired: AtomicBool,
    mode: Mutex<ResponseMode>,
    requests: Mutex<Vec<Request>>,
    pending_probe: CancellationToken,
}

impl Origin {
    async fn start() -> Self {
        let state = Arc::new(OriginState {
            bytes: (0..SIZE).map(|offset| (offset % 251) as u8).collect(),
            expired: AtomicBool::new(false),
            mode: Mutex::default(),
            requests: Mutex::default(),
            pending_probe: CancellationToken::new(),
        });
        let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", socket.local_addr().unwrap());
        let origin = state.clone();
        let listener = tokio::spawn(async move {
            while let Ok((stream, _)) = socket.accept().await {
                let origin = origin.clone();
                tokio::spawn(async move {
                    let _ = origin.respond(stream).await;
                });
            }
        });
        Self {
            base,
            state,
            listener,
        }
    }

    fn url(&self, target: &str) -> String {
        format!("{}{target}", self.base)
    }

    fn mode(&self, mode: ResponseMode) {
        *self.state.mode.lock().unwrap() = mode;
    }

    fn take_requests(&self) -> Vec<Request> {
        std::mem::take(&mut self.state.requests.lock().unwrap())
    }
}

impl Drop for Origin {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

impl Request {
    async fn read(stream: &mut TcpStream) -> io::Result<Self> {
        let mut headers = Vec::new();
        while !headers.ends_with(b"\r\n\r\n") {
            headers.push(stream.read_u8().await?);
            if headers.len() > 8192 {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        let headers = std::str::from_utf8(&headers).unwrap();
        let mut lines = headers.lines();
        let target = lines.next().unwrap().split_whitespace().nth(1).unwrap();
        let mut range = None;
        let mut conditional = false;
        for (name, value) in lines.filter_map(|line| line.split_once(':')) {
            if name.eq_ignore_ascii_case("range") {
                let (start, end) = value
                    .trim()
                    .strip_prefix("bytes=")
                    .unwrap()
                    .split_once('-')
                    .unwrap();
                range = Some((start.parse().unwrap(), end.parse::<usize>().unwrap() + 1));
            } else if name.eq_ignore_ascii_case("if-range") {
                conditional = true;
            }
        }
        Ok(Self {
            target: target.to_owned(),
            range,
            conditional,
        })
    }
}

impl OriginState {
    async fn respond(&self, mut stream: TcpStream) -> io::Result<()> {
        let request = Request::read(&mut stream).await?;
        self.requests.lock().unwrap().push(request.clone());
        let expired = self.expired.load(Ordering::Acquire);
        match request.target.as_str() {
            "/old" | "/file?signature=old" if expired => {
                return stream
                    .write_all(
                        b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
            }
            "/old" | "/fresh" => {
                return stream
                    .write_all(b"HTTP/1.1 302 Found\r\nLocation: /file\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
            }
            "/pending" => {
                self.pending_probe.cancel();
                let _ = stream.read_u8().await;
                return Ok(());
            }
            _ => {}
        }

        let mode = *self.mode.lock().unwrap();
        let etag = match mode {
            ResponseMode::ChangeFinalValidator => "\"version-2\"",
            ResponseMode::WeakReplacementValidator => "W/\"version-1\"",
            _ => "\"version-1\"",
        };
        if let Some((start, end)) = request
            .range
            .filter(|_| !request.conditional || mode != ResponseMode::IgnoreConditionalRange)
        {
            assert!(start < end && end <= SIZE);
            let headers = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{SIZE}\r\nContent-Length: {}\r\nETag: {etag}\r\nConnection: close\r\n\r\n",
                end - 1,
                end - start
            );
            stream.write_all(headers.as_bytes()).await?;
            if !expired && request.conditional {
                // Leave both ranges incomplete without relying on a simulated network speed.
                stream.write_all(&self.bytes[start..start + PREFIX]).await?;
                let _ = stream.read_u8().await;
                return Ok(());
            }
            let changed_offset = SIZE / 2 + 23;
            if mode == ResponseMode::ChangeSavedByte
                && matches!(
                    request.target.as_str(),
                    "/file?signature=fresh" | "/mirror/file"
                )
                && (start..end).contains(&changed_offset)
            {
                let mut altered = self.bytes[start..end].to_vec();
                altered[changed_offset - start] ^= 1;
                stream.write_all(&altered).await?;
            } else {
                stream.write_all(&self.bytes[start..end]).await?;
            }
        } else {
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {SIZE}\r\nETag: {etag}\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(headers.as_bytes()).await?;
            stream.write_all(&self.bytes).await?;
        }
        stream.shutdown().await
    }
}

async fn expired_download(origin: &Origin, directory: &Path, target: &str) -> (Engine, Download) {
    let engine = Engine::open(directory.join("state")).unwrap();
    let added = engine
        .add(AddRequest {
            url: origin.url(target),
            directory: directory.to_str().unwrap().to_owned(),
            file_name: Some("payload.bin".into()),
            connections: Some(2),
        })
        .await
        .unwrap();
    assert!(added.added_at_ms.is_some());
    assert_eq!(added.completed_at_ms, None);
    observe(&engine, &added.id, |item| {
        item.state == DownloadState::Downloading
            && item.segments.len() == 2
            && item
                .segments
                .iter()
                .all(|part| part.written >= (PREFIX / 2) as u64)
    })
    .await;
    engine.pause(&added.id).unwrap();
    let paused = observe(&engine, &added.id, |item| {
        item.state == DownloadState::Paused
    })
    .await;
    origin.state.expired.store(true, Ordering::Release);
    engine.resume(&added.id).unwrap();
    let failed = observe(&engine, &added.id, |item| {
        item.state == DownloadState::Failed
    })
    .await;
    assert!(failed.error.as_deref().unwrap_or_default().contains("403"));
    assert_eq!(
        failed.error_code,
        Some(DownloadErrorCode::LinkRefreshRequired)
    );
    assert_eq!(
        serde_json::to_value(&failed).unwrap()["errorCode"],
        "link_refresh_required"
    );
    assert_eq!(failed.added_at_ms, added.added_at_ms);
    assert_eq!(failed.completed_at_ms, None);
    assert_eq!(failed.segments, paused.segments);
    assert!((PREFIX as u64..=2 * PREFIX as u64).contains(&failed.bytes_written));
    origin.take_requests();
    (engine, failed)
}

fn conditional_ranges(requests: &[Request]) -> Vec<(usize, usize)> {
    let mut ranges: Vec<_> = requests
        .iter()
        .filter(|request| request.conditional)
        .map(|request| request.range.unwrap())
        .collect();
    ranges.sort_unstable();
    ranges
}

fn saved_ranges(download: &Download) -> Vec<(usize, usize)> {
    download
        .segments
        .iter()
        .map(|part| (part.start as usize, (part.start + part.written) as usize))
        .collect()
}

fn sampled_ranges(download: &Download) -> Vec<(usize, usize)> {
    const SAMPLE: usize = 64 * 1024;
    let mut ranges: Vec<_> = saved_ranges(download)
        .into_iter()
        .flat_map(|(start, end)| {
            if end - start > 2 * SAMPLE {
                vec![(start, start + SAMPLE), (end - SAMPLE, end)]
            } else {
                vec![(start, end)]
            }
        })
        .collect();
    ranges.sort_unstable();
    ranges
}

fn missing_ranges(download: &Download) -> Vec<(usize, usize)> {
    download
        .segments
        .iter()
        .map(|part| ((part.start + part.written) as usize, part.end as usize))
        .collect()
}

fn assert_progress_unchanged(current: &Download, prior: &Download) {
    assert_eq!(current.id, prior.id);
    assert_eq!(current.bytes_written, prior.bytes_written);
    assert_eq!(current.segments, prior.segments);
}

async fn assert_complete(engine: &Engine, id: &str, origin: &Origin, directory: &Path) -> Download {
    let completed = observe(engine, id, |item| item.state == DownloadState::Completed).await;
    assert_eq!(completed.bytes_written, SIZE as u64);
    assert_eq!(completed.error_code, None);
    assert!(completed.completed_at_ms.unwrap() >= completed.added_at_ms.unwrap());
    assert_eq!(
        std::fs::read(directory.join(&completed.file_name)).unwrap(),
        origin.state.bytes
    );
    completed
}

#[tokio::test]
async fn fresh_redirect_to_same_file_fetches_only_missing_ranges() {
    let origin = Origin::start().await;
    let directory = TempDir::new().unwrap();
    let (engine, failed) = expired_download(&origin, directory.path(), "/old").await;
    engine.set_queue_held(true).unwrap();
    let link = origin.url("/fresh");
    let queued = engine.replace_link(&failed.id, &link).await.unwrap();

    assert_eq!(queued.url, link);
    assert_eq!(queued.error_code, None);
    assert_progress_unchanged(&queued, &failed);
    assert!(!engine.has_transfer_work());
    assert_eq!(
        engine.download(&failed.id).unwrap().state,
        DownloadState::Queued
    );
    let probes = origin.take_requests();
    assert!(!probes.is_empty());
    assert!(conditional_ranges(&probes).is_empty());
    engine.set_queue_held(false).unwrap();
    let completed = assert_complete(&engine, &failed.id, &origin, directory.path()).await;
    let requests = origin.take_requests();
    assert_eq!(conditional_ranges(&requests), missing_ranges(&failed));
    assert!(requests.iter().all(|request| request.range.is_some()));
    drop(engine);
    let engine = reopen(&directory.path().join("state")).await;
    let persisted = engine.download(&failed.id).unwrap();
    assert_eq!(persisted.added_at_ms, failed.added_at_ms);
    assert_eq!(persisted.completed_at_ms, completed.completed_at_ms);
}

#[tokio::test]
async fn a_pausing_download_already_offers_a_new_link() {
    let origin = Origin::start().await;
    let directory = TempDir::new().unwrap();
    let engine = Engine::open(directory.path().join("state")).unwrap();
    let id = engine
        .add(AddRequest {
            url: origin.url("/old"),
            directory: directory.path().to_str().unwrap().to_owned(),
            file_name: Some("payload.bin".into()),
            connections: Some(2),
        })
        .await
        .unwrap()
        .id;
    observe(&engine, &id, |item| item.bytes_written > 0).await;
    assert!(!engine.can_replace_link(&id));
    // The worker cannot run before the next await, so the pause is still saving its progress.
    assert_eq!(engine.pause(&id).unwrap().state, DownloadState::Pausing);
    assert!(engine.can_replace_link(&id));
    let link = origin.url("/fresh");
    assert!(matches!(
        engine.replace_link(&id, &link).await,
        Err(Error::StillStopping)
    ));
    observe(&engine, &id, |item| item.state == DownloadState::Paused).await;
    assert!(engine.can_replace_link(&id));
    origin.state.expired.store(true, Ordering::Release);
    engine.replace_link(&id, &link).await.unwrap();
    assert_complete(&engine, &id, &origin, directory.path()).await;
}

#[tokio::test]
async fn authorization_failure_without_the_stage_has_no_refresh_hint() {
    let origin = Origin::start().await;
    let directory = TempDir::new().unwrap();
    let (engine, failed) = expired_download(&origin, directory.path(), "/old").await;
    std::fs::remove_file(
        directory
            .path()
            .join(format!(".bododownload-{}.part", failed.id)),
    )
    .unwrap();
    drop(engine);
    let engine = reopen(&directory.path().join("state")).await;
    assert_eq!(engine.download(&failed.id).unwrap().error_code, None);
    engine.resume(&failed.id).unwrap();
    let failed = observe(&engine, &failed.id, |item| {
        item.state == DownloadState::Failed
    })
    .await;
    assert!(failed.error.as_deref().unwrap().contains("403"));
    assert_eq!(failed.error_code, None);
}

#[tokio::test]
async fn renewed_query_checks_both_durable_ranges_before_resuming() {
    let origin = Origin::start().await;
    let directory = TempDir::new().unwrap();
    let (engine, failed) = expired_download(&origin, directory.path(), "/file?signature=old").await;
    let link = origin.url("/file?signature=fresh");
    let queued = engine.replace_link(&failed.id, &link).await.unwrap();

    assert_eq!(queued.url, link);
    assert_progress_unchanged(&queued, &failed);
    assert_complete(&engine, &failed.id, &origin, directory.path()).await;
    let requests = origin.take_requests();
    let verification: Vec<_> = requests
        .iter()
        .filter_map(|request| request.conditional.then(|| request.range.unwrap()))
        .collect();
    // Only the query changed, so the same entity is checked at both ends of each saved range.
    let sampled = sampled_ranges(&failed);
    let (saved, missing) = verification.split_at(sampled.len());
    let mut checked = saved.to_vec();
    checked.sort_unstable();
    assert_eq!(checked, sampled);
    let mut received = missing.to_vec();
    received.sort_unstable();
    assert_eq!(received, missing_ranges(&failed));
    assert!(requests.iter().all(|request| request.range.is_some()));
}

#[tokio::test]
async fn changed_saved_byte_at_a_new_path_is_rejected_without_mutation() {
    let origin = Origin::start().await;
    let directory = TempDir::new().unwrap();
    let (engine, failed) = expired_download(&origin, directory.path(), "/file?signature=old").await;
    let stage = directory
        .path()
        .join(format!(".bododownload-{}.part", failed.id));
    let saved = std::fs::read(&stage).unwrap();
    let queue_file = directory.path().join("state/queue.json");
    let snapshot = std::fs::read(&queue_file).unwrap();
    // A different path is a different resource: every saved byte is compared.
    let link = origin.url("/mirror/file");
    origin.mode(ResponseMode::ChangeSavedByte);

    assert!(matches!(
        engine.replace_link(&failed.id, &link).await,
        Err(Error::ReplacementMismatch)
    ));
    let after = engine.download(&failed.id).unwrap();
    assert_progress_unchanged(&after, &failed);
    assert_eq!(after.url, failed.url);
    assert_eq!(after.state, DownloadState::Failed);
    assert_eq!(std::fs::read(stage).unwrap(), saved);
    assert_eq!(std::fs::read(queue_file).unwrap(), snapshot);
    assert!(!directory.path().join("payload.bin").exists());
    let checked = conditional_ranges(&origin.take_requests());
    assert_eq!(checked, saved_ranges(&failed));

    origin.mode(ResponseMode::Normal);
    engine.replace_link(&failed.id, &link).await.unwrap();
    assert_complete(&engine, &failed.id, &origin, directory.path()).await;
}

#[tokio::test]
async fn replacement_resume_retains_progress_when_range_fails_even_after_restart() {
    let origin = Origin::start().await;
    let directory = TempDir::new().unwrap();
    let (engine, failed) = expired_download(&origin, directory.path(), "/old").await;
    let link = origin.url("/fresh");
    let stage = directory
        .path()
        .join(format!(".bododownload-{}.part", failed.id));
    let saved = std::fs::read(&stage).unwrap();

    origin.mode(ResponseMode::IgnoreConditionalRange);
    engine.replace_link(&failed.id, &link).await.unwrap();
    let blocked = observe(&engine, &failed.id, |item| {
        item.state == DownloadState::Failed
    })
    .await;
    assert_progress_unchanged(&blocked, &failed);
    assert_eq!(
        blocked.error_code,
        Some(DownloadErrorCode::LinkRefreshRequired)
    );
    assert_eq!(blocked.url, link);
    assert_eq!(std::fs::read(&stage).unwrap(), saved);
    assert!(!directory.path().join("payload.bin").exists());
    assert!(origin
        .take_requests()
        .iter()
        .all(|request| request.range.is_some()));

    drop(engine);
    let engine = reopen(&directory.path().join("state")).await;
    let persisted = engine.download(&failed.id).unwrap();
    assert_eq!(
        persisted.error_code,
        Some(DownloadErrorCode::LinkRefreshRequired)
    );
    engine.resume(&failed.id).unwrap();
    let blocked = observe(&engine, &failed.id, |item| {
        item.state == DownloadState::Failed
    })
    .await;
    assert_progress_unchanged(&blocked, &failed);
    assert_eq!(std::fs::read(&stage).unwrap(), saved);
    assert!(origin
        .take_requests()
        .iter()
        .all(|request| request.range.is_some()));

    origin.mode(ResponseMode::Normal);
    engine.resume(&failed.id).unwrap();
    assert_complete(&engine, &failed.id, &origin, directory.path()).await;
    let requests = origin.take_requests();
    assert!(requests.iter().all(|request| request.range.is_some()));
    let mut ranges = conditional_ranges(&requests);
    // An earlier canceled range can still reach the server during the final attempt.
    ranges.dedup();
    assert_eq!(ranges, missing_ranges(&failed));
}

#[tokio::test]
async fn checking_a_fresh_link_waits_for_the_download_conditions() {
    let origin = Origin::start().await;
    let directory = TempDir::new().unwrap();
    let (engine, failed) = expired_download(&origin, directory.path(), "/file?signature=old").await;
    let link = origin.url("/mirror/file");
    engine
        .set_transfer_policy(bododownload_engine::TransferPolicy {
            wifi_only: true,
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine.replace_link(&failed.id, &link).await,
        Err(Error::Waiting("Waiting for Wi-Fi"))
    ));
    assert!(origin.take_requests().is_empty());
    let after = engine.download(&failed.id).unwrap();
    assert_progress_unchanged(&after, &failed);
    assert_eq!(after.url, failed.url);
    engine
        .set_conditions(bododownload_engine::Conditions {
            wifi: Some(true),
            ..Default::default()
        })
        .unwrap();
    engine.replace_link(&failed.id, &link).await.unwrap();
    assert_complete(&engine, &failed.id, &origin, directory.path()).await;
}

#[tokio::test]
async fn retry_starts_over_when_the_partial_file_of_a_replaced_link_is_gone() {
    let origin = Origin::start().await;
    let directory = TempDir::new().unwrap();
    let (engine, failed) = expired_download(&origin, directory.path(), "/file?signature=old").await;
    engine.set_queue_held(true).unwrap();
    engine
        .replace_link(&failed.id, &origin.url("/mirror/file"))
        .await
        .unwrap();
    let stage = format!(".bododownload-{}.part", failed.id);
    std::fs::remove_file(directory.path().join(stage)).unwrap();
    engine.set_queue_held(false).unwrap();
    observe(&engine, &failed.id, |d| d.state == DownloadState::Failed).await;
    engine.resume(&failed.id).unwrap();
    assert_complete(&engine, &failed.id, &origin, directory.path()).await;
}

#[tokio::test]
async fn replacement_rejects_changed_or_weak_validator_at_same_final_url() {
    let origin = Origin::start().await;
    let directory = TempDir::new().unwrap();
    let (engine, failed) = expired_download(&origin, directory.path(), "/old").await;
    let link = origin.url("/fresh");

    for mode in [
        ResponseMode::ChangeFinalValidator,
        ResponseMode::WeakReplacementValidator,
    ] {
        origin.mode(mode);
        assert!(matches!(
            engine.replace_link(&failed.id, &link).await,
            Err(Error::ReplacementMismatch)
        ));
        let after = engine.download(&failed.id).unwrap();
        assert_progress_unchanged(&after, &failed);
        assert_eq!(after.url, failed.url);
        assert_eq!(after.state, DownloadState::Failed);
        assert!(conditional_ranges(&origin.take_requests()).is_empty());
    }
}

#[tokio::test]
async fn dropped_verification_releases_the_reservation_for_a_fresh_attempt() {
    let origin = Origin::start().await;
    let directory = TempDir::new().unwrap();
    let (engine, failed) = expired_download(&origin, directory.path(), "/old").await;
    let replacement = {
        let engine = engine.clone();
        let id = failed.id.clone();
        let link = origin.url("/pending");
        tokio::spawn(async move { engine.replace_link(&id, &link).await })
    };

    tokio::time::timeout(
        Duration::from_secs(5),
        origin.state.pending_probe.cancelled(),
    )
    .await
    .expect("replacement probe never reached the server");
    assert!(matches!(
        engine.resume(&failed.id),
        Err(Error::StillStopping)
    ));
    replacement.abort();
    assert!(replacement.await.unwrap_err().is_cancelled());
    assert_progress_unchanged(&engine.download(&failed.id).unwrap(), &failed);

    let link = origin.url("/fresh");
    engine.replace_link(&failed.id, &link).await.unwrap();
    assert_complete(&engine, &failed.id, &origin, directory.path()).await;
}

#[tokio::test]
async fn cancel_during_verification_wins_and_removes_the_partial_file() {
    let origin = Origin::start().await;
    let directory = TempDir::new().unwrap();
    let (engine, failed) = expired_download(&origin, directory.path(), "/old").await;
    let stage = directory
        .path()
        .join(format!(".bododownload-{}.part", failed.id));
    assert!(stage.exists());
    let replacement = {
        let engine = engine.clone();
        let id = failed.id.clone();
        let link = origin.url("/pending");
        tokio::spawn(async move { engine.replace_link(&id, &link).await })
    };

    tokio::time::timeout(
        Duration::from_secs(5),
        origin.state.pending_probe.cancelled(),
    )
    .await
    .expect("replacement probe never reached the server");
    assert_eq!(
        engine.cancel(&failed.id).unwrap().state,
        DownloadState::Canceled
    );
    assert!(matches!(replacement.await.unwrap(), Err(Error::Stopped)));
    assert!(!stage.exists());
    let canceled = engine.download(&failed.id).unwrap();
    assert_eq!(canceled.state, DownloadState::Canceled);
    assert_eq!(canceled.error_code, None);
    assert_eq!(canceled.url, failed.url);
    assert!(!directory.path().join("payload.bin").exists());
}

#[tokio::test]
async fn fresh_link_before_any_bytes_restarts_in_place_under_the_existing_schedule() {
    let origin = Origin::start().await;
    origin.state.expired.store(true, Ordering::Release);
    let dir = TempDir::new().unwrap();
    let state = dir.path().join("state");
    let engine = Engine::open(state.clone()).unwrap();
    let job = engine
        .add(AddRequest {
            url: origin.url("/old"),
            directory: dir.path().to_string_lossy().into_owned(),
            file_name: Some("mine.bin".into()),
            connections: Some(2),
        })
        .await
        .unwrap();
    let failed = observe(&engine, &job.id, |d| d.state == DownloadState::Failed).await;
    assert_eq!(failed.bytes_written, 0);
    assert!(failed.error.as_ref().unwrap().contains("403"));
    assert_eq!(
        failed.error_code,
        Some(DownloadErrorCode::LinkRefreshRequired)
    );
    assert!(engine.can_replace_link(&job.id));
    drop(engine);
    let engine = reopen(&state).await;
    assert_eq!(
        engine.download(&job.id).unwrap().error_code,
        failed.error_code
    );
    drop(engine);

    // Simulate a previous client that stored only the HTTP error.
    let journal = state.join("queue.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&journal).unwrap()).unwrap();
    saved["downloads"][0]["download"]["errorCode"] = serde_json::Value::Null;
    std::fs::write(&journal, serde_json::to_vec(&saved).unwrap()).unwrap();
    let engine = reopen(&state).await;
    assert_eq!(
        engine.download(&job.id).unwrap().error_code,
        failed.error_code
    );
    assert!(engine.can_replace_link(&job.id));
    origin.take_requests();
    engine
        .set_transfer_policy(bododownload_engine::TransferPolicy {
            wifi_only: true,
            ..Default::default()
        })
        .unwrap();
    let link = origin.url("/fresh");
    let queued = engine.replace_link(&job.id, &link).await.unwrap();
    assert!(!engine.can_replace_link(&job.id));
    assert_eq!(queued.id, job.id);
    assert_eq!(queued.state, DownloadState::Queued);
    assert_eq!(queued.url, link);
    assert_eq!(queued.file_name, job.file_name);
    assert_eq!(queued.directory, job.directory);
    assert_eq!(queued.added_at_ms, job.added_at_ms);
    assert!(queued.error.is_none() && queued.error_code.is_none());
    assert_eq!(engine.list().len(), 1);
    assert!(origin.take_requests().is_empty());
    engine
        .set_conditions(bododownload_engine::Conditions {
            wifi: Some(true),
            ..Default::default()
        })
        .unwrap();
    assert_complete(&engine, &job.id, &origin, dir.path()).await;
}

#[tokio::test]
async fn a_fresh_link_cannot_bypass_expected_size_or_replace_a_remote_request() {
    let origin = Origin::start().await;
    origin.state.expired.store(true, Ordering::Release);
    let dir = TempDir::new().unwrap();
    let engine = Engine::open(dir.path().join("state")).unwrap();
    let request = AddRequest {
        url: origin.url("/old"),
        directory: dir.path().to_string_lossy().into_owned(),
        file_name: Some("mine.bin".into()),
        connections: None,
    };
    let local = engine
        .add_with_expected_length(request.clone(), Some(7))
        .await
        .unwrap();
    let remote = engine
        .add_remote(request, 7, 0, "peer", "one")
        .await
        .unwrap();
    for id in [&local.id, &remote.id] {
        observe(&engine, id, |d| d.state == DownloadState::Failed).await;
    }
    let link = origin.url("/fresh");
    assert!(matches!(
        engine.replace_link(&remote.id, &link).await,
        Err(Error::NoResumableProgress)
    ));
    assert_eq!(engine.download(&remote.id).unwrap().error_code, None);
    assert!(!engine.can_replace_link(&remote.id));
    assert!(engine.can_replace_link(&local.id));
    assert!(matches!(
        engine.replace_link(&local.id, "file:///no").await,
        Err(Error::InvalidUrl)
    ));
    engine.replace_link(&local.id, &link).await.unwrap();
    let failed = observe(&engine, &local.id, |d| d.state == DownloadState::Failed).await;
    assert_eq!(failed.error.unwrap(), Error::UnexpectedLength.to_string());
    assert!(!dir.path().join(local.file_name).exists());
}

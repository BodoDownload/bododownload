use bododownload_engine::{AddRequest, Download, DownloadState, Engine, Error, Segment};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

const MIB: usize = 1024 * 1024;

struct Fixture {
    url: String,
    data: Arc<Vec<u8>>,
    active_peak: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<(usize, usize)>>>,
    wrong_validator: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

#[derive(Clone)]
struct Server {
    data: Arc<Vec<u8>>,
    with_ranges: bool,
    timing: Timing,
    active: Arc<AtomicUsize>,
    active_peak: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<(usize, usize)>>>,
    wrong_validator: Arc<AtomicBool>,
}

#[derive(Clone)]
enum Timing {
    Constant(Duration),
    UnknownLength,
    BrokenSequential(Arc<AtomicUsize>),
    IgnoreConditionalRanges(Arc<AtomicUsize>),
    LateTail {
        original_end: usize,
        peer_delay: Duration,
    },
    EarlyRefresh {
        original_end: usize,
        replacement_sent: CancellationToken,
        slow_range_finished: Arc<AtomicBool>,
    },
    StallRange(usize, usize),
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct ActiveRequest(Arc<AtomicUsize>);

impl Drop for ActiveRequest {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn fixture(size: usize, with_ranges: bool, delay: Duration) -> Fixture {
    fixture_with_timing(size, with_ranges, Timing::Constant(delay)).await
}

async fn fixture_with_timing(size: usize, with_ranges: bool, timing: Timing) -> Fixture {
    let server = Server {
        data: Arc::new(
            (0..size)
                .map(|index| (index.wrapping_mul(31) % 251) as u8)
                .collect(),
        ),
        with_ranges,
        timing,
        active: Arc::default(),
        active_peak: Arc::default(),
        requests: Arc::default(),
        wrong_validator: Arc::default(),
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/transfer.bin", listener.local_addr().unwrap());
    let task = tokio::spawn({
        let server = server.clone();
        async move {
            while let Ok((stream, _)) = listener.accept().await {
                let server = server.clone();
                tokio::spawn(async move {
                    let _ = server.respond(stream).await;
                });
            }
        }
    });
    Fixture {
        url,
        data: server.data,
        active_peak: server.active_peak,
        requests: server.requests,
        wrong_validator: server.wrong_validator,
        task,
    }
}

impl Server {
    async fn respond(self, mut stream: TcpStream) -> std::io::Result<()> {
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(stream.read_u8().await?);
            if request.len() > 8192 {
                return Ok(());
            }
        }
        let request = String::from_utf8(request).unwrap();
        let mut range = None;
        let mut has_validator = false;
        for line in request.lines() {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            if name.eq_ignore_ascii_case("range") {
                let (start, inclusive_end) = value
                    .trim()
                    .strip_prefix("bytes=")
                    .unwrap()
                    .split_once('-')
                    .unwrap();
                range = Some((
                    start.parse::<usize>().unwrap(),
                    inclusive_end.parse::<usize>().unwrap() + 1,
                ));
            }
            if name.eq_ignore_ascii_case("if-range") {
                assert_eq!(value.trim(), "\"version-1\"");
                has_validator = true;
            }
        }

        let _active = has_validator.then(|| {
            if let Some((start, end)) = range {
                self.requests.lock().unwrap().push((start, end));
            }
            let active = self.active.fetch_add(1, Ordering::Relaxed) + 1;
            self.active_peak.fetch_max(active, Ordering::Relaxed);
            ActiveRequest(self.active.clone())
        });

        if let Timing::StallRange(start, end) = &self.timing {
            if has_validator && range == Some((*start, *end)) {
                // Wait for the client to drop the stalled request without sending headers.
                let _ = stream.read_u8().await;
                return Ok(());
            }
        }

        if let Timing::BrokenSequential(requests) = &self.timing {
            match requests.fetch_add(1, Ordering::Relaxed) {
                0 => {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        self.data.len() + MIB
                    );
                    stream.write_all(head.as_bytes()).await?;
                    stream.write_all(&vec![0xFF; 2 * MIB]).await?;
                    return stream.shutdown().await;
                }
                1 => {
                    assert!(range.is_none());
                    stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await?;
                    return stream.shutdown().await;
                }
                _ => assert!(range.is_none()),
            }
        }

        let mut serve_ranges = self.with_ranges;
        if let Timing::IgnoreConditionalRanges(full_requests) = &self.timing {
            serve_ranges = !has_validator;
            if range.is_none() {
                full_requests.fetch_add(1, Ordering::Relaxed);
            }
        }
        let encoding = "Connection: close\r\n";
        let (start, end, headers) = match range.filter(|_| serve_ranges) {
            Some((start, end)) => {
                let etag = if has_validator && self.wrong_validator.load(Ordering::Relaxed) {
                    "version-2"
                } else {
                    "version-1"
                };
                let headers = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\nContent-Length: {}\r\nETag: \"{etag}\"\r\n{encoding}\r\n",
                    end - 1, self.data.len(), end - start
                );
                (start, end, headers)
            }
            None => {
                let length = if matches!(&self.timing, Timing::UnknownLength) {
                    String::new()
                } else {
                    format!("Content-Length: {}\r\n", self.data.len())
                };
                let headers = format!("HTTP/1.1 200 OK\r\n{length}{encoding}\r\n");
                (0, self.data.len(), headers)
            }
        };
        stream.write_all(headers.as_bytes()).await?;
        for (index, chunk) in self.data[start..end].chunks(64 * 1024).enumerate() {
            let delay = match &self.timing {
                Timing::Constant(delay) => *delay,
                Timing::UnknownLength
                | Timing::BrokenSequential(_)
                | Timing::IgnoreConditionalRanges(_)
                | Timing::StallRange(..) => Duration::ZERO,
                Timing::LateTail {
                    original_end,
                    peer_delay,
                } => {
                    if start == 0 && end == *original_end {
                        if index < 32 {
                            Duration::ZERO
                        } else {
                            Duration::from_millis(35)
                        }
                    } else {
                        *peer_delay
                    }
                }
                Timing::EarlyRefresh {
                    original_end,
                    replacement_sent,
                    ..
                } => {
                    if start >= *original_end && index == 192 {
                        // Keep the peers active after they have sent 12 MiB, until the
                        // replacement response arrives or a broken implementation times out.
                        let _ = tokio::time::timeout(
                            Duration::from_secs(3),
                            replacement_sent.cancelled(),
                        )
                        .await;
                    }
                    if start == 0 && end == *original_end && index >= 24 {
                        Duration::from_millis(80)
                    } else {
                        Duration::ZERO
                    }
                }
            };
            if end - start > 1 && !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            stream.write_all(chunk).await?;
        }
        if let Timing::EarlyRefresh {
            original_end,
            replacement_sent,
            slow_range_finished,
        } = &self.timing
        {
            if end == *original_end {
                if start == 0 {
                    slow_range_finished.store(true, Ordering::Relaxed);
                } else {
                    replacement_sent.cancel();
                }
            }
        }
        stream.shutdown().await
    }
}

fn request(fixture: &Fixture, directory: &Path, connections: usize) -> AddRequest {
    AddRequest {
        url: fixture.url.clone(),
        directory: directory.to_str().unwrap().to_owned(),
        file_name: Some("transfer.bin".into()),
        connections: Some(connections),
    }
}

async fn observe(engine: &Engine, id: &str, condition: impl Fn(&Download) -> bool) -> Download {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let download = engine
                .list()
                .into_iter()
                .find(|item| item.id == id)
                .unwrap();
            if condition(&download) {
                return download;
            }
            assert_ne!(
                download.state,
                DownloadState::Failed,
                "{:?}",
                download.error
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("timed out waiting for the expected download state")
}

async fn reopen(directory: &Path) -> Engine {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match Engine::open(directory.to_owned()) {
                Ok(engine) => return engine,
                Err(Error::QueueInUse) => tokio::time::sleep(Duration::from_millis(10)).await,
                Err(error) => panic!("{error}"),
            }
        }
    })
    .await
    .expect("engine did not release its queue")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_download_matches_source_and_preserves_existing_file() {
    let fixture = fixture(8 * MIB + 37, true, Duration::from_millis(3)).await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let preserved = destination.path().join("transfer.bin");
    std::fs::write(&preserved, b"existing contents").unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();

    let added = engine
        .add(request(&fixture, destination.path(), 3))
        .await
        .unwrap();
    let complete = observe(&engine, &added.id, |item| {
        item.state == DownloadState::Completed
    })
    .await;

    assert_eq!(complete.file_name, "transfer (1).bin");
    assert_eq!(complete.bytes_written, fixture.data.len() as u64);
    assert_eq!(std::fs::read(&preserved).unwrap(), b"existing contents");
    assert_eq!(
        std::fs::read(destination.path().join(complete.file_name)).unwrap(),
        *fixture.data
    );
    assert!(fixture.active_peak.load(Ordering::Relaxed) >= 2);
    drop(engine);
    assert_eq!(
        reopen(queue.path()).await.list()[0].state,
        DownloadState::Completed
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn paused_offsets_survive_relaunch_and_resume_from_durable_prefixes() {
    let fixture = fixture(12 * MIB, true, Duration::from_millis(10)).await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();

    let added = engine
        .add(request(&fixture, destination.path(), 3))
        .await
        .unwrap();
    observe(&engine, &added.id, |item| item.bytes_written > MIB as u64).await;
    engine.pause(&added.id).unwrap();
    let paused = observe(&engine, &added.id, |item| {
        item.state == DownloadState::Paused
    })
    .await;
    assert!(paused.bytes_written > 0 && paused.bytes_written < fixture.data.len() as u64);
    drop(engine);

    let engine = reopen(queue.path()).await;
    let restored = engine.list().pop().unwrap();
    assert_eq!(restored.state, DownloadState::Paused);
    assert_eq!(restored.segments, paused.segments);
    fixture.requests.lock().unwrap().clear();
    engine.resume(&restored.id).unwrap();
    let complete = observe(&engine, &restored.id, |item| {
        item.state == DownloadState::Completed
    })
    .await;
    assert_eq!(
        std::fs::read(destination.path().join(complete.file_name)).unwrap(),
        *fixture.data
    );
    let resumed_ranges = fixture.requests.lock().unwrap();
    for segment in paused.segments {
        if segment.written > 0 && segment.written < segment.end - segment.start {
            assert!(resumed_ranges.contains(&(
                (segment.start + segment.written) as usize,
                segment.end as usize,
            )));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resumed_single_range_is_split_before_starting_a_stalled_request() {
    const SIZE: usize = 18 * MIB;
    const HALF: usize = SIZE / 2;
    const WRITTEN: usize = HALF + MIB / 2;
    const ID: &str = "f787d4fc-b2a7-4555-95ad-8ca4f29ce351";

    let fixture = fixture_with_timing(SIZE, true, Timing::StallRange(WRITTEN, SIZE)).await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let directory = destination.path().canonicalize().unwrap();
    let paused = Download {
        id: ID.into(),
        url: fixture.url.clone(),
        file_name: "transfer.bin".into(),
        directory: directory.to_str().unwrap().into(),
        state: DownloadState::Paused,
        bytes_written: WRITTEN as u64,
        total_bytes: Some(SIZE as u64),
        speed_bps: 0,
        connections: 0,
        error: None,
        segments: vec![
            Segment {
                start: 0,
                end: HALF as u64,
                written: HALF as u64,
            },
            Segment {
                start: HALF as u64,
                end: SIZE as u64,
                written: (WRITTEN - HALF) as u64,
            },
        ],
    };
    let journal = serde_json::json!({
        "version": 1,
        "downloads": [{
            "download": paused,
            "requested_connections": 2,
            "validator": {"resource": fixture.url, "etag": "\"version-1\"", "length": SIZE},
            "ready_to_publish": false
        }]
    });
    std::fs::write(
        queue.path().join("queue.json"),
        serde_json::to_vec(&journal).unwrap(),
    )
    .unwrap();
    std::fs::write(
        directory.join(format!(".bododownload-{ID}.part")),
        &fixture.data[..WRITTEN],
    )
    .unwrap();

    let engine = Engine::open(queue.path().to_owned()).unwrap();
    engine.resume(ID).unwrap();
    let complete = tokio::time::timeout(
        Duration::from_secs(3),
        observe(&engine, ID, |item| item.state == DownloadState::Completed),
    )
    .await
    .unwrap_or_else(|_| {
        panic!(
            "resume did not split the original range: {:?}",
            fixture.requests.lock().unwrap()
        )
    });
    let mut ranges = fixture.requests.lock().unwrap().clone();
    ranges.sort_unstable();
    let middle = WRITTEN + (SIZE - WRITTEN) / 2;
    assert_eq!(ranges, [(WRITTEN, middle), (middle, SIZE)]);
    assert_eq!(
        std::fs::read(directory.join(complete.file_name)).unwrap(),
        *fixture.data
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_range_is_split_without_requesting_its_written_prefix_again() {
    const SIZE: usize = 64 * MIB;
    const TAIL_END: usize = SIZE / 4;

    let fixture = fixture_with_timing(
        SIZE,
        true,
        Timing::LateTail {
            original_end: TAIL_END,
            // An uncapped peer would qualify the slow worker for early refresh.
            // The peers stay below the early refresh threshold during the initial check.
            peer_delay: Duration::from_millis(6),
        },
    )
    .await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();

    let added = engine
        .add(request(&fixture, destination.path(), 4))
        .await
        .unwrap();
    let complete = observe(&engine, &added.id, |item| {
        item.state == DownloadState::Completed
    })
    .await;

    assert_eq!(complete.bytes_written, SIZE as u64);
    assert_eq!(
        std::fs::read(destination.path().join(complete.file_name)).unwrap(),
        *fixture.data
    );
    let requests = fixture.requests.lock().unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|&&range| range == (0, TAIL_END))
            .count(),
        1,
        "the original slow range should be requested exactly once"
    );
    let mut suffix: Vec<_> = requests
        .iter()
        .copied()
        .filter(|&(start, end)| {
            start < TAIL_END && end <= TAIL_END && (start, end) != (0, TAIL_END)
        })
        .collect();
    suffix.sort_unstable();
    assert!(
        suffix.len() >= 2,
        "the slow suffix was not split: {requests:?}"
    );
    assert!(
        suffix[0].0 >= MIB,
        "the first MiB was written before the split"
    );
    assert_eq!(suffix.last().unwrap().1, TAIL_END);
    for pair in suffix.windows(2) {
        assert_eq!(pair[0].1, pair[1].0, "the split suffix must be contiguous");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_stream_refresh_resumes_only_its_unwritten_bytes_before_peers_finish() {
    const SIZE: usize = 64 * MIB;
    const RANGE_SIZE: usize = SIZE / 4;

    let replacement_sent = CancellationToken::new();
    let slow_range_finished = Arc::new(AtomicBool::new(false));
    let fixture = fixture_with_timing(
        SIZE,
        true,
        Timing::EarlyRefresh {
            original_end: RANGE_SIZE,
            replacement_sent: replacement_sent.clone(),
            slow_range_finished: slow_range_finished.clone(),
        },
    )
    .await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();

    let added = engine
        .add(request(&fixture, destination.path(), 4))
        .await
        .unwrap();
    let complete = observe(&engine, &added.id, |item| {
        item.state == DownloadState::Completed
    })
    .await;

    assert!(
        replacement_sent.is_cancelled(),
        "a replacement should release the waiting peers"
    );
    assert!(
        !slow_range_finished.load(Ordering::Relaxed),
        "the original slow request should stop before sending its tail"
    );
    assert_eq!(complete.bytes_written, SIZE as u64);
    assert_eq!(
        std::fs::read(destination.path().join(complete.file_name)).unwrap(),
        *fixture.data
    );

    let requests = fixture.requests.lock().unwrap();
    assert_eq!(
        requests.len(),
        5,
        "expected four initial ranges and one retry: {requests:?}"
    );
    for index in 0..4 {
        let original = (index * RANGE_SIZE, (index + 1) * RANGE_SIZE);
        assert_eq!(
            requests
                .iter()
                .filter(|&&request| request == original)
                .count(),
            1
        );
    }
    let &(start, end) = requests
        .iter()
        .find(|&&(start, end)| start > 0 && end == RANGE_SIZE)
        .expect("the replacement must retain its original end");
    assert!(
        start >= MIB && start < end,
        "the written prefix should be skipped: {start}..{end}"
    );
}

#[tokio::test]
async fn changed_validator_fails_without_publishing() {
    let fixture = fixture(4 * MIB + 1, true, Duration::from_millis(1)).await;
    fixture.wrong_validator.store(true, Ordering::Relaxed);
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();

    let added = engine
        .add(request(&fixture, destination.path(), 2))
        .await
        .unwrap();
    let failed = observe(&engine, &added.id, |item| {
        item.state == DownloadState::Failed
    })
    .await;

    assert!(failed.error.unwrap().contains("byte range"));
    assert!(!destination.path().join(failed.file_name).exists());
    assert_eq!(failed.bytes_written, 0);
}

#[tokio::test]
async fn ordinary_response_is_downloaded_sequentially() {
    let fixture = fixture(MIB + 123, false, Duration::ZERO).await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();

    let added = engine
        .add(request(&fixture, destination.path(), 8))
        .await
        .unwrap();
    let complete = observe(&engine, &added.id, |item| {
        item.state == DownloadState::Completed
    })
    .await;

    assert_eq!(complete.segments.len(), 1);
    assert!(fixture.requests.lock().unwrap().is_empty());
    assert_eq!(
        std::fs::read(destination.path().join(complete.file_name)).unwrap(),
        *fixture.data
    );
}

#[tokio::test]
async fn mismatch_with_the_browsers_expected_length_never_publishes_a_file() {
    for timing in [Timing::Constant(Duration::ZERO), Timing::UnknownLength] {
        let fixture = fixture_with_timing(MIB + 123, false, timing).await;
        let queue = TempDir::new().unwrap();
        let destination = TempDir::new().unwrap();
        let engine = Engine::open(queue.path().to_owned()).unwrap();

        let added = engine
            .add_with_expected_length(
                request(&fixture, destination.path(), 4),
                Some(3 * MIB as u64),
            )
            .await
            .unwrap();
        let failed = observe(&engine, &added.id, |item| {
            item.state == DownloadState::Failed
        })
        .await;

        assert!(failed.error.unwrap().contains("file size differs"));
        assert!(!destination.path().join(failed.file_name).exists());
    }
}

#[tokio::test]
async fn remote_admission_reserves_space_and_preserves_request_identity_after_reopen() {
    // A listener that neither reads nor replies keeps accepted transfers pending without writing a body.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let state = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let physical = fs2::available_space(destination.path()).unwrap();
    let budget = (physical / 2).min(8 * 1024 * MIB as u64);
    let reserve = physical - budget;
    let expected = budget / 2 + budget / 4;
    let request = AddRequest {
        url: format!("http://{}/transfer.bin", listener.local_addr().unwrap()),
        directory: destination.path().join(".").to_str().unwrap().to_owned(),
        file_name: Some("transfer.bin".into()),
        connections: Some(1),
    };
    let engine = Engine::open(state.path().to_owned()).unwrap();
    let (first, second) = tokio::join!(
        engine.add_remote(request.clone(), expected, reserve, "one", "first"),
        engine.add_remote(request.clone(), expected, reserve, "one", "second"),
    );
    let (accepted, accepted_request, rejected_request) = match (first, second) {
        (
            Ok(accepted),
            Err(Error::InsufficientSpace {
                required,
                available,
            }),
        ) => {
            assert_eq!(required, expected);
            assert!(available < required);
            (accepted, "first", "second")
        }
        (
            Err(Error::InsufficientSpace {
                required,
                available,
            }),
            Ok(accepted),
        ) => {
            assert_eq!(required, expected);
            assert!(available < required);
            (accepted, "second", "first")
        }
        (first, second) => {
            panic!("expected one admission and one rejection, got {first:?}, {second:?}")
        }
    };
    assert!(matches!(
        engine.remote_download(&accepted.id, "other-peer"),
        Err(Error::NotFound)
    ));
    assert_eq!(
        engine.remote_download(&accepted.id, "one").unwrap().id,
        accepted.id
    );
    engine.pause(&accepted.id).unwrap();
    observe(&engine, &accepted.id, |item| {
        item.state == DownloadState::Paused
    })
    .await;
    drop(engine);

    let engine = reopen(state.path()).await;
    assert!(
        engine
            .available_remote_space(destination.path(), reserve)
            .unwrap()
            < expected
    );
    let replay = engine
        .add_remote(request.clone(), expected, reserve, "one", accepted_request)
        .await
        .unwrap();
    assert_eq!(replay.id, accepted.id);
    assert_eq!(replay.state, DownloadState::Paused);
    let mut different = request.clone();
    different.file_name = Some("different.bin".into());
    assert!(matches!(
        engine
            .add_remote(different, expected, reserve, "one", accepted_request)
            .await,
        Err(Error::RemoteRequestConflict)
    ));
    engine.cancel(&accepted.id).unwrap();
    let next = engine
        .add_remote(request, expected, reserve, "one", rejected_request)
        .await
        .unwrap();
    assert_ne!(next.id, accepted.id);
    engine.cancel(&next.id).unwrap();
    drop(engine);
    drop(reopen(state.path()).await);
}

#[tokio::test]
async fn remote_length_caps_the_stage_even_when_the_server_omits_content_length() {
    let expected = 2 * MIB as u64;
    let fixture = fixture_with_timing(3 * MIB + 123, false, Timing::UnknownLength).await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();
    assert!(matches!(
        engine
            .add_remote(
                request(&fixture, destination.path(), 4),
                0,
                0,
                "peer",
                "zero"
            )
            .await,
        Err(Error::InvalidExpectedLength)
    ));
    let added = engine
        .add_remote(
            request(&fixture, destination.path(), 4),
            expected,
            0,
            "peer",
            "oversize",
        )
        .await
        .unwrap();
    assert_eq!(added.total_bytes, Some(expected));
    let failed = observe(&engine, &added.id, |item| {
        item.state == DownloadState::Failed
    })
    .await;
    assert!(!destination.path().join(failed.file_name).exists());
    let stage = destination
        .path()
        .join(format!(".bododownload-{}.part", failed.id));
    assert!(std::fs::metadata(stage).unwrap().len() <= expected);
}

#[tokio::test]
async fn remote_transfers_publish_exact_bodies_with_and_without_ranges() {
    for with_ranges in [true, false] {
        let fixture = fixture_with_timing(5 * MIB + 17, with_ranges, Timing::UnknownLength).await;
        let queue = TempDir::new().unwrap();
        let destination = TempDir::new().unwrap();
        let engine = Engine::open(queue.path().to_owned()).unwrap();
        let added = engine
            .add_remote(
                request(&fixture, destination.path(), 4),
                fixture.data.len() as u64,
                MIB as u64,
                "peer",
                "valid",
            )
            .await
            .unwrap();
        let complete = observe(&engine, &added.id, |item| {
            item.state == DownloadState::Completed
        })
        .await;
        assert_eq!(
            std::fs::read(destination.path().join(complete.file_name)).unwrap(),
            *fixture.data
        );
    }
}

#[tokio::test]
async fn size_probe_reads_headers_without_starting_a_transfer() {
    let state = TempDir::new().unwrap();
    let engine = Engine::open(state.path().to_owned()).unwrap();
    let fixture = fixture(257, true, Duration::ZERO).await;
    assert_eq!(engine.probe_size(&fixture.url).await.unwrap(), Some(257));
    let unknown = fixture_with_timing(257, false, Timing::UnknownLength).await;
    assert_eq!(engine.probe_size(&unknown.url).await.unwrap(), None);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/size", listener.local_addr().unwrap());
    let release = CancellationToken::new();
    let server = tokio::spawn({
        let release = release.clone();
        async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            assert!(String::from_utf8(request)
                .unwrap()
                .to_ascii_lowercase()
                .contains("range: bytes=0-0"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 22000000000\r\n\r\n")
                .await
                .unwrap();
            release.cancelled().await;
        }
    });
    let result = tokio::time::timeout(Duration::from_secs(3), engine.probe_size(&url)).await;
    release.cancel();
    assert_eq!(result.unwrap().unwrap(), Some(22_000_000_000));
    server.await.unwrap();
    assert!(engine.list().is_empty());
    assert!(!state.path().join("queue.json").exists());
    assert!(matches!(
        engine.probe_size("https://u:p@example.com/archive").await,
        Err(Error::InvalidUrl)
    ));
}

#[tokio::test]
async fn interrupted_sequential_download_retries_with_a_clean_stage() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let fixture = fixture_with_timing(
        3 * MIB + 123,
        false,
        Timing::BrokenSequential(attempts.clone()),
    )
    .await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();

    let added = engine
        .add(request(&fixture, destination.path(), 8))
        .await
        .unwrap();
    let complete = observe(&engine, &added.id, |item| {
        item.state == DownloadState::Completed
    })
    .await;

    assert_eq!(attempts.load(Ordering::Relaxed), 3);
    assert_eq!(complete.bytes_written, fixture.data.len() as u64);
    assert_eq!(complete.total_bytes, Some(fixture.data.len() as u64));
    assert_eq!(
        std::fs::read(destination.path().join(complete.file_name)).unwrap(),
        *fixture.data
    );
}

#[tokio::test]
async fn server_that_ignores_conditional_ranges_falls_back_to_a_full_download() {
    let full_requests = Arc::new(AtomicUsize::new(0));
    let fixture = fixture_with_timing(
        5 * MIB + 123,
        true,
        Timing::IgnoreConditionalRanges(full_requests.clone()),
    )
    .await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();

    let added = engine
        .add(request(&fixture, destination.path(), 4))
        .await
        .unwrap();
    let complete = observe(&engine, &added.id, |item| {
        item.state == DownloadState::Completed
    })
    .await;

    assert!(!fixture.requests.lock().unwrap().is_empty());
    assert_eq!(full_requests.load(Ordering::Relaxed), 1);
    assert_eq!(complete.segments.len(), 1);
    assert_eq!(
        std::fs::read(destination.path().join(complete.file_name)).unwrap(),
        *fixture.data
    );
}

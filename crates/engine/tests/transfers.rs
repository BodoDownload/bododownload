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

#[path = "difficult_servers/mod.rs"]
mod difficult_servers;
#[path = "replace_link/mod.rs"]
mod replacement;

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
    /// Serves at most `cap` ranges at once and drops every extra connection before answering,
    /// like servers that cap connections per client without saying so.
    CapConnections {
        cap: usize,
        delay: Duration,
    },
    UnknownLength,
    BrokenSequential(Arc<AtomicUsize>),
    IgnoreConditionalRanges(Arc<AtomicUsize>),
    /// The range `0..original_end` sends `prefix` bytes and then nothing until the client drops
    /// it. Every other range waits for that prefix, then arrives at full speed.
    LateTail {
        original_end: usize,
        prefix: usize,
        prefix_sent: CancellationToken,
    },
    EarlyRefresh {
        original_end: usize,
        replacement_sent: CancellationToken,
        slow_range_finished: Arc<AtomicBool>,
    },
    StallRanges(Vec<(usize, usize)>),
    /// Every connection gets about 1 MB/s for the bytes before this offset.
    SlowBefore(usize),
    /// Every range response ends after this many bytes, like a proxy that recycles connections.
    CloseAfter(usize),
    HoldAfterPrefix(CancellationToken),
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

        if let Timing::CapConnections { cap, .. } = &self.timing {
            if has_validator && self.active.load(Ordering::Relaxed) > *cap {
                return Ok(());
            }
        }

        if let Timing::StallRanges(ranges) = &self.timing {
            if has_validator && range.is_some_and(|span| ranges.contains(&span)) {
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
        if let Timing::LateTail {
            original_end,
            prefix,
            prefix_sent,
        } = &self.timing
        {
            if has_validator {
                if (start, end) == (0, *original_end) {
                    stream.write_all(&self.data[..*prefix]).await?;
                    prefix_sent.cancel();
                    // Hold the rest until the client gives up on this request.
                    let _ = stream.read_u8().await;
                    return Ok(());
                }
                prefix_sent.cancelled().await;
            }
        }
        for (index, chunk) in self.data[start..end].chunks(64 * 1024).enumerate() {
            if matches!(&self.timing, Timing::CloseAfter(limit) if index * 64 * 1024 >= *limit) {
                return stream.shutdown().await;
            }
            if let Timing::HoldAfterPrefix(release) = &self.timing {
                if has_validator && index == 16 {
                    tokio::select! {
                        biased;
                        _ = stream.read_u8() => return Ok(()),
                        _ = release.cancelled() => {}
                    }
                }
            }
            let delay = match &self.timing {
                Timing::Constant(delay) | Timing::CapConnections { delay, .. } => *delay,
                Timing::UnknownLength
                | Timing::BrokenSequential(_)
                | Timing::IgnoreConditionalRanges(_)
                | Timing::HoldAfterPrefix(_)
                | Timing::CloseAfter(_)
                | Timing::LateTail { .. }
                | Timing::StallRanges(_) => Duration::ZERO,
                Timing::SlowBefore(offset) if start < *offset => Duration::from_millis(60),
                Timing::SlowBefore(_) => Duration::ZERO,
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

/// The original range is requested once. Later requests continue it up to its end without a gap.
/// A request can name more than it delivers, since another one can take over its far end.
/// Returns where the later requests start.
fn continued_from(requests: &[(usize, usize)], range: (usize, usize)) -> usize {
    let mut pieces: Vec<_> = requests
        .iter()
        .copied()
        .filter(|&(start, end)| start >= range.0 && end <= range.1 && end > 1)
        .collect();
    pieces.sort_unstable_by_key(|&(start, end)| (start, std::cmp::Reverse(end)));
    let original = pieces.iter().position(|&piece| piece == range);
    pieces.remove(original.expect("the original request"));
    assert!(!pieces.is_empty(), "nothing continued it: {requests:?}");
    for pair in pieces.windows(2) {
        assert!(
            pair[0].0 < pair[1].0 && pair[1].0 <= pair[0].1,
            "{requests:?}"
        );
    }
    assert_eq!(pieces.last().unwrap().1, range.1, "{requests:?}");
    pieces[0].0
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
async fn simultaneous_downloads_share_one_live_speed_limit() {
    let fixture = fixture(256 * 1024, false, Duration::ZERO).await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();
    engine.set_speed_limit(Some(512 * 1024)).unwrap();

    let started = std::time::Instant::now();
    let first = engine
        .add(request(&fixture, destination.path(), 1))
        .await
        .unwrap();
    let second = engine
        .add(request(&fixture, destination.path(), 1))
        .await
        .unwrap();
    let (first, second) = tokio::join!(
        observe(&engine, &first.id, |item| item.state
            == DownloadState::Completed),
        observe(&engine, &second.id, |item| item.state
            == DownloadState::Completed)
    );
    assert!(started.elapsed() >= Duration::from_millis(950));
    for item in [first, second] {
        assert_eq!(
            std::fs::read(destination.path().join(item.file_name)).unwrap(),
            *fixture.data
        );
    }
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
async fn server_that_drops_extra_connections_still_completes_the_download() {
    let fixture = fixture_with_timing(
        32 * MIB,
        true,
        Timing::CapConnections {
            cap: 2,
            delay: Duration::from_millis(30),
        },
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

    assert_eq!(
        std::fs::read(destination.path().join(complete.file_name)).unwrap(),
        *fixture.data
    );
}

#[tokio::test]
async fn a_server_that_keeps_closing_connections_still_completes_the_download() {
    let fixture = fixture_with_timing(8 * MIB, true, Timing::CloseAfter(1280 * 1024)).await;
    let dir = TempDir::new().unwrap();
    let engine = Engine::open(dir.path().join("state")).unwrap();
    let id = engine
        .add(request(&fixture, dir.path(), 1))
        .await
        .unwrap()
        .id;
    let done = observe(&engine, &id, |d| {
        matches!(d.state, DownloadState::Completed | DownloadState::Failed)
    })
    .await;
    assert_eq!(done.state, DownloadState::Completed, "{:?}", done.error);
    assert!(fixture.requests.lock().unwrap().len() > 5);
    assert_eq!(
        std::fs::read(dir.path().join("transfer.bin")).unwrap(),
        *fixture.data
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_connection_limits_keep_saved_ranges_and_follow_the_default_after_reset() {
    let release = CancellationToken::new();
    let fixture =
        fixture_with_timing(40 * MIB, true, Timing::HoldAfterPrefix(release.clone())).await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();
    engine.set_default_connections(2).unwrap();
    let mut add = request(&fixture, destination.path(), 2);
    add.connections = None;
    let id = engine.add(add).await.unwrap().id;
    assert!(matches!(
        engine.set_default_connections(0),
        Err(Error::InvalidConnectionCount)
    ));
    assert!(matches!(
        engine.set_connection_override(&id, Some(65)),
        Err(Error::InvalidConnectionCount)
    ));
    assert_eq!(engine.connection_override(&id).unwrap(), None);
    let mib = MIB as u64;
    observe(&engine, &id, |d| {
        d.connections == 2 && d.bytes_written == 2 * mib
    })
    .await;
    engine.set_default_connections(4).unwrap();
    let four = observe(&engine, &id, |d| {
        d.connections == 4 && d.bytes_written == 6 * mib
    })
    .await;
    assert_eq!(four.state, DownloadState::Downloading);
    assert_eq!(fixture.requests.lock().unwrap().len(), 6);
    engine.set_connection_override(&id, Some(1)).unwrap();
    observe(&engine, &id, |d| {
        d.connections == 1 && d.bytes_written == 7 * mib
    })
    .await;
    engine.set_default_connections(3).unwrap();
    assert_eq!(engine.connection_override(&id).unwrap(), Some(1));
    engine.pause(&id).unwrap();
    let paused = observe(&engine, &id, |d| d.state == DownloadState::Paused).await;
    assert_eq!(paused.connections, 0);
    assert_eq!(paused.bytes_written, 7 * mib);
    #[cfg(windows)]
    {
        let part = destination.path().join(format!(".bododownload-{id}.part"));
        let file = std::fs::File::open(part).unwrap();
        assert!(fs2::FileExt::allocated_size(&file).unwrap() < file.metadata().unwrap().len());
    }
    drop(engine);
    let engine = reopen(queue.path()).await;
    engine.set_default_connections(3).unwrap();
    assert_eq!(engine.connection_override(&id).unwrap(), Some(1));
    assert_eq!(engine.download(&id).unwrap().segments, paused.segments);
    engine.resume(&id).unwrap();
    observe(&engine, &id, |d| {
        d.connections == 1 && d.bytes_written == 8 * mib
    })
    .await;
    engine.set_connection_override(&id, None).unwrap();
    observe(&engine, &id, |d| {
        d.connections == 3 && d.bytes_written == 11 * mib
    })
    .await;
    engine.set_default_connections(2).unwrap();
    observe(&engine, &id, |d| {
        d.connections == 2 && d.bytes_written == 13 * mib
    })
    .await;
    release.cancel();
    let done = observe(&engine, &id, |d| d.state == DownloadState::Completed).await;
    let path = destination.path().join(done.file_name);
    assert_eq!(std::fs::read(&path).unwrap(), *fixture.data);
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_SPARSE_FILE;
        assert_eq!(
            path.metadata().unwrap().file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE,
            0
        );
    }
    assert!(matches!(
        engine.set_connection_override(&id, Some(1)),
        Err(Error::InvalidState(DownloadState::Completed))
    ));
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
async fn idle_workers_split_two_stalled_ranges() {
    const RANGE: usize = 8 * MIB;
    let fixture = fixture_with_timing(
        4 * RANGE,
        true,
        Timing::StallRanges(vec![(0, RANGE), (RANGE, 2 * RANGE)]),
    )
    .await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();
    let added = engine
        .add(request(&fixture, destination.path(), 4))
        .await
        .unwrap();
    let completed = observe(&engine, &added.id, |item| {
        item.state == DownloadState::Completed
    })
    .await;

    let requested = fixture.requests.lock().unwrap().clone();
    for start in [0, RANGE] {
        assert_eq!(continued_from(&requested, (start, start + RANGE)), start);
    }
    for healthy in [2 * RANGE, 3 * RANGE] {
        let inside = |&&(start, end): &&(usize, usize)| start >= healthy && end <= healthy + RANGE;
        assert_eq!(requested.iter().filter(inside).count(), 1, "{requested:?}");
    }
    assert_eq!(
        std::fs::read(destination.path().join(completed.file_name)).unwrap(),
        *fixture.data
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn finished_connections_keep_helping_the_last_slow_range() {
    // One connection needs 112 pauses of 60 ms for the first range, almost 7 seconds. Four of
    // them need a quarter of that.
    const RANGE: usize = 7 * MIB;
    let fixture = fixture_with_timing(4 * RANGE, true, Timing::SlowBefore(RANGE)).await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();
    let started = std::time::Instant::now();
    let added = engine
        .add(request(&fixture, destination.path(), 4))
        .await
        .unwrap();
    let complete = observe(&engine, &added.id, |item| {
        item.state == DownloadState::Completed
    })
    .await;
    let elapsed = started.elapsed();
    let requests = fixture.requests.lock().unwrap();
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?} {requests:?}");
    assert!(continued_from(&requests, (0, RANGE)) > 0, "{requests:?}");
    assert_eq!(complete.bytes_written, 4 * RANGE as u64);
    assert_eq!(
        std::fs::read(destination.path().join(complete.file_name)).unwrap(),
        *fixture.data
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resumed_single_range_is_split_before_starting_a_stalled_request() {
    const SIZE: usize = 18 * MIB;
    const HALF: usize = SIZE / 2;
    const WRITTEN: usize = HALF + MIB / 2;
    const ID: &str = "f787d4fc-b2a7-4555-95ad-8ca4f29ce351";

    let fixture = fixture_with_timing(SIZE, true, Timing::StallRanges(vec![(WRITTEN, SIZE)])).await;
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
        error_code: None,
        added_at_ms: None,
        completed_at_ms: None,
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
async fn short_stalled_range_continues_from_the_written_prefix() {
    // The last range is too small to trigger the early skew check.
    const RANGE: usize = 4 * MIB;
    let fixture = fixture_with_timing(
        4 * RANGE,
        true,
        Timing::LateTail {
            original_end: RANGE,
            prefix: MIB,
            prefix_sent: CancellationToken::new(),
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
    assert_eq!(complete.bytes_written, (4 * RANGE) as u64);
    assert_eq!(
        std::fs::read(destination.path().join(complete.file_name)).unwrap(),
        *fixture.data
    );
    let requests = fixture.requests.lock().unwrap();
    assert_eq!(continued_from(&requests, (0, RANGE)), MIB);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_range_that_stalls_near_its_end_moves_to_another_connection() {
    // Too much is written for the early restart of a slow range.
    const RANGE: usize = 32 * MIB;
    const PREFIX: usize = 28 * MIB;
    let fixture = fixture_with_timing(
        4 * RANGE,
        true,
        Timing::LateTail {
            original_end: RANGE,
            prefix: PREFIX,
            prefix_sent: CancellationToken::new(),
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
    assert_eq!(
        std::fs::read(destination.path().join(complete.file_name)).unwrap(),
        *fixture.data
    );
    let requests = fixture.requests.lock().unwrap();
    // Everything that arrived is kept.
    assert_eq!(continued_from(&requests, (0, RANGE)), PREFIX);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_range_is_split_without_requesting_its_written_prefix_again() {
    // Driven by events, not delays: the first range stalls after 12 MiB and leaves 20 MiB. Its
    // peers start only after that prefix, and a peer range of 32 MiB never reaches the four times
    // 12 MiB that would make the stalled range an outlier to restart instead of split.
    const SIZE: usize = 128 * MIB;
    const TAIL_END: usize = SIZE / 4;
    const PREFIX: usize = 12 * MIB;

    let fixture = fixture_with_timing(
        SIZE,
        true,
        Timing::LateTail {
            original_end: TAIL_END,
            prefix: PREFIX,
            prefix_sent: CancellationToken::new(),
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
    assert_eq!(continued_from(&requests, (0, TAIL_END)), PREFIX);
    let suffix = requests
        .iter()
        .filter(|&&(start, end)| start >= PREFIX && end <= TAIL_END);
    assert!(
        suffix.count() >= 2,
        "the slow suffix was not split: {requests:?}"
    );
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
    for index in 0..4 {
        let original = (index * RANGE_SIZE, (index + 1) * RANGE_SIZE);
        assert_eq!(
            requests
                .iter()
                .filter(|&&request| request == original)
                .count(),
            1,
            "each initial range is requested once: {requests:?}"
        );
    }
    // The slow range is retried from its first unwritten byte. Whether that tail goes back as one
    // request or is split across connections that already finished depends on timing (a slow
    // Windows runner splits it), so check what matters: the pieces cover the unwritten tail
    // exactly once and skip the written prefix. A slow runner may also refresh the tail of
    // another range; those retries must stay inside their own range (the file check above
    // already proves every byte arrived exactly right).
    let (mut retries, others): (Vec<(usize, usize)>, Vec<(usize, usize)>) = requests
        .iter()
        .copied()
        .filter(|&(start, end)| end % RANGE_SIZE != 0 || start % RANGE_SIZE != 0)
        .partition(|&(start, _)| start < RANGE_SIZE);
    for &(start, end) in &others {
        assert!(
            start / RANGE_SIZE == (end - 1) / RANGE_SIZE,
            "a retry must not cross into another range: {requests:?}"
        );
    }
    retries.sort_unstable();
    assert!(
        !retries.is_empty(),
        "the slow range must be retried: {requests:?}"
    );
    let start = retries[0].0;
    assert!(
        start >= MIB && start < RANGE_SIZE,
        "the written prefix should be skipped: {requests:?}"
    );
    let mut next = start;
    for &(piece_start, piece_end) in &retries {
        assert_eq!(
            piece_start, next,
            "retries must not overlap or leave gaps: {requests:?}"
        );
        next = piece_end;
    }
    assert_eq!(
        next, RANGE_SIZE,
        "retries must end at the slow range's end: {requests:?}"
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

/// Android ends a process without warning, so nothing can save the queue at that moment.
#[test]
fn only_a_recovering_queue_goes_on_by_itself_after_the_process_is_killed() {
    let runtime = || tokio::runtime::Runtime::new().unwrap();
    let server = runtime();
    let fixture = server.block_on(fixture(8 * MIB, true, Duration::ZERO));
    for recovers in [true, false] {
        let queue = TempDir::new().unwrap();
        let destination = TempDir::new().unwrap();
        let app = runtime();
        let id = app.block_on(async {
            let engine = Engine::open(queue.path().to_owned()).unwrap();
            if recovers {
                engine.recover_interrupted();
            }
            engine.set_speed_limit(Some(MIB as u64)).unwrap();
            let request = request(&fixture, destination.path(), 2);
            let id = engine.add(request).await.unwrap().id;
            let journal = queue.path().join("queue.json");
            observe(&engine, &id, |_| {
                let saved = std::fs::read(&journal).unwrap();
                let saved: serde_json::Value = serde_json::from_slice(&saved).unwrap();
                saved["downloads"][0]["download"]["bytesWritten"].as_u64() > Some(0)
            })
            .await;
            id
        });
        // Drops every task where it stands.
        app.shutdown_background();

        runtime().block_on(async {
            let engine = reopen(queue.path()).await;
            engine.set_speed_limit(None).unwrap();
            let saved = engine.download(&id).unwrap();
            assert!(saved.bytes_written > 0);
            engine.start_queued().unwrap();
            if !recovers {
                assert_eq!(saved.state, DownloadState::Paused);
                engine.resume(&id).unwrap();
            }
            observe(&engine, &id, |item| item.state == DownloadState::Completed).await;
            let file = std::fs::read(destination.path().join("transfer.bin")).unwrap();
            assert!(file == *fixture.data);
        });
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_paused_by_quitting_continue_first_after_relaunch() {
    let fixture = fixture(8 * MIB, true, Duration::ZERO).await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();
    engine.set_max_active(1).unwrap();
    engine.set_speed_limit(Some(256 * 1024)).unwrap();
    let named = |name: &str| AddRequest {
        file_name: Some(name.into()),
        ..request(&fixture, destination.path(), 2)
    };

    let running = engine.add(named("running.bin")).await.unwrap();
    observe(&engine, &running.id, |item| item.bytes_written > 0).await;
    let waiting = engine.add(named("waiting.bin")).await.unwrap();
    assert_eq!(waiting.state, DownloadState::Queued);
    // Quitting stops new starts before pausing, as the desktop Quit does.
    engine.suspend_dispatch();
    engine.checkpoint_before_exit().unwrap();
    observe(&engine, &running.id, |item| {
        item.state == DownloadState::Paused
    })
    .await;
    drop(engine);

    let engine = reopen(queue.path()).await;
    engine.start_queued().unwrap();
    let state = |id: &str| engine.download(id).unwrap().state;
    assert!(
        matches!(
            state(&running.id),
            DownloadState::Preparing | DownloadState::Downloading
        ),
        "{:?}",
        state(&running.id)
    );
    assert_eq!(state(&waiting.id), DownloadState::Queued);

    // A pause the user chose stays paused after the next relaunch.
    engine.pause(&waiting.id).unwrap();
    engine.pause(&running.id).unwrap();
    observe(&engine, &running.id, |item| {
        item.state == DownloadState::Paused
    })
    .await;
    drop(engine);
    let engine = reopen(queue.path()).await;
    assert_eq!(
        engine.download(&running.id).unwrap().state,
        DownloadState::Paused
    );
}

#[cfg(unix)]
#[tokio::test]
async fn folder_without_write_access_fails_with_a_clear_reason() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = fixture(MIB, true, Duration::ZERO).await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    std::fs::set_permissions(destination.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::File::create(destination.path().join("probe")).is_ok() {
        return; // Running as root: folder permissions do not apply.
    }
    let engine = Engine::open(queue.path().to_owned()).unwrap();

    let added = engine
        .add(request(&fixture, destination.path(), 2))
        .await
        .unwrap();
    let failed = observe(&engine, &added.id, |item| {
        item.state == DownloadState::Failed
    })
    .await;
    std::fs::set_permissions(destination.path(), std::fs::Permissions::from_mode(0o755)).unwrap();

    let error = failed.error.unwrap();
    assert!(
        error.contains("isn't allowed to save in this folder"),
        "{error}"
    );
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
async fn transfer_end_events_follow_live_queue_completion() {
    let fixture = fixture(257, true, Duration::ZERO).await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();
    let mut events = engine.transfer_events();

    engine.set_max_active(1).unwrap();
    engine.set_queue_held(true).unwrap();
    let first = engine
        .add(request(&fixture, destination.path(), 1))
        .await
        .unwrap();
    let second = engine
        .add(request(&fixture, destination.path(), 1))
        .await
        .unwrap();
    assert!(events.try_recv().is_err());
    engine.set_queue_held(false).unwrap();

    for (id, is_idle) in [(&first.id, false), (&second.id, true)] {
        let event = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&event.id, id);
        assert_eq!(event.state, DownloadState::Completed);
        assert_eq!(event.queue_idle, is_idle);
        assert!(destination.path().join(event.file_name).is_file());
    }
    assert!(events.try_recv().is_err());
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
    // A failed partial that cannot resume may already be gone; if it remains, it respects the cap.
    match std::fs::metadata(stage) {
        Ok(metadata) => assert!(metadata.len() <= expected),
        Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::NotFound),
    }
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forced_stop_resumes_from_periodic_checkpoint() {
    use std::io::ErrorKind;
    use std::process::{Child, Command, Stdio};

    const QUEUE_ENV: &str = "BODODOWNLOAD_TEST_CRASH_QUEUE";
    const REQUEST_ENV: &str = "BODODOWNLOAD_TEST_CRASH_REQUEST";

    if let Some(directory) = std::env::var_os(QUEUE_ENV) {
        // Run this exact test in a separate process so cleanup cannot save fresh progress.
        let request = serde_json::from_str(&std::env::var(REQUEST_ENV).unwrap()).unwrap();
        let engine = Engine::open(directory.into()).unwrap();
        engine.add(request).await.unwrap();
        tokio::time::sleep(Duration::from_secs(25)).await;
        panic!("parent did not stop the transfer process");
    }

    struct TransferChild(Child);

    impl Drop for TransferChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let release = CancellationToken::new();
    let fixture =
        fixture_with_timing(8 * MIB, true, Timing::HoldAfterPrefix(release.clone())).await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let mut child = TransferChild(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "forced_stop_resumes_from_periodic_checkpoint",
                "--nocapture",
            ])
            .env(QUEUE_ENV, queue.path())
            .env(
                REQUEST_ENV,
                serde_json::to_string(&request(&fixture, destination.path(), 2)).unwrap(),
            )
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let journal = queue.path().join("queue.json");
    // Generous: a CI VM's antivirus scans the freshly spawned test binary before it
    // runs. Real failures still end the wait at once through the asserts below.
    let checkpoint = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "transfer process exited early"
            );
            match std::fs::read(&journal) {
                Ok(bytes) => {
                    let snapshot: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                    if let Some(download) = snapshot.pointer("/downloads/0/download") {
                        let download: Download = serde_json::from_value(download.clone()).unwrap();
                        assert_ne!(
                            download.state,
                            DownloadState::Failed,
                            "{:?}",
                            download.error
                        );
                        if download.state == DownloadState::Downloading
                            && download.segments.len() == 2
                            && download
                                .segments
                                .iter()
                                .all(|range| range.written >= 512 * 1024)
                        {
                            break download;
                        }
                    }
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => panic!("could not read the checkpoint: {error}"),
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("timed out waiting for the on-disk checkpoint");

    child.0.kill().unwrap();
    assert!(!child.0.wait().unwrap().success());
    assert!(!destination.path().join("transfer.bin").exists());

    let engine = reopen(queue.path()).await;
    let restored = engine.list().pop().unwrap();
    assert_eq!(restored.state, DownloadState::Paused);
    assert_eq!(restored.segments, checkpoint.segments);
    fixture.requests.lock().unwrap().clear();
    release.cancel();
    engine.resume(&restored.id).unwrap();
    let complete = observe(&engine, &restored.id, |item| {
        item.state == DownloadState::Completed
    })
    .await;
    let expected_ranges: Vec<_> = checkpoint
        .segments
        .iter()
        .map(|range| ((range.start + range.written) as usize, range.end as usize))
        .collect();
    let mut requested_ranges = fixture.requests.lock().unwrap().clone();
    requested_ranges.sort_unstable();
    assert_eq!(requested_ranges, expected_ranges);
    assert_eq!(
        std::fs::read(destination.path().join(complete.file_name)).unwrap(),
        *fixture.data
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn second_download_from_one_site_gets_a_fair_share_without_thrashing() {
    // Ranges of 8 MiB at 640 KiB/s each never finish during this test, so the second
    // download can only start because the first gives it connections.
    let fixture = fixture(64 * MIB, true, Duration::from_millis(100)).await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();
    let first = engine
        .add(request(&fixture, destination.path(), 8))
        .await
        .unwrap();
    observe(&engine, &first.id, |item| item.connections == 8).await;

    let added = std::time::Instant::now();
    let second = engine
        .add(request(&fixture, destination.path(), 8))
        .await
        .unwrap();
    observe(&engine, &second.id, |item| item.bytes_written > 0).await;
    assert!(
        added.elapsed() < Duration::from_secs(9),
        "{:?}",
        added.elapsed()
    );
    observe(&engine, &second.id, |item| item.connections >= 3).await;

    // Once shared, nobody trades connections back and forth.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let settled = fixture.requests.lock().unwrap().len();
    tokio::time::sleep(Duration::from_secs(6)).await;
    let later = fixture.requests.lock().unwrap().len();
    assert!(
        later - settled <= 2,
        "{settled} -> {later} requests: {:?}",
        fixture.requests.lock().unwrap()
    );
    for id in [&first.id, &second.id] {
        let item = engine.download(id).unwrap();
        assert_eq!(item.state, DownloadState::Downloading);
        assert!(item.connections >= 3, "{} connections", item.connections);
    }

    // Every byte written around a handed-over connection is the source's byte.
    for id in [&first.id, &second.id] {
        engine.pause(id).unwrap();
        let paused = observe(&engine, id, |item| item.state == DownloadState::Paused).await;
        let stage = std::fs::read(
            destination
                .path()
                .join(format!(".bododownload-{}.part", paused.id)),
        )
        .unwrap();
        for segment in &paused.segments {
            let range = segment.start as usize..(segment.start + segment.written) as usize;
            assert!(stage[range.clone()] == fixture.data[range], "{segment:?}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn third_download_from_one_site_starts_while_two_others_share_it() {
    // Ranges of 8 MiB at about 210 KiB/s each never finish during this test. Both earlier
    // downloads keep range requests queued for the site, so the third one starts only if a
    // slot given up for it reaches it rather than the request queued first.
    let fixture = fixture(64 * MIB, true, Duration::from_millis(300)).await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();
    let first = engine
        .add(request(&fixture, destination.path(), 8))
        .await
        .unwrap();
    observe(&engine, &first.id, |item| item.connections == 8).await;
    let second = engine
        .add(request(&fixture, destination.path(), 8))
        .await
        .unwrap();
    observe(&engine, &second.id, |item| item.connections >= 3).await;

    let added = std::time::Instant::now();
    let third = engine
        .add(request(&fixture, destination.path(), 8))
        .await
        .unwrap();
    observe(&engine, &third.id, |item| item.bytes_written > 0).await;
    assert!(
        added.elapsed() < Duration::from_secs(6),
        "{:?}",
        added.elapsed()
    );
    observe(&engine, &third.id, |item| item.connections >= 2).await;
    for id in [&first.id, &second.id, &third.id] {
        let item = engine.download(id).unwrap();
        assert_eq!(item.state, DownloadState::Downloading);
        assert!(item.connections >= 2, "{} connections", item.connections);
    }
}

#[tokio::test]
async fn organized_downloads_keep_custom_destinations_and_existing_files() {
    let server = fixture(65536, false, Duration::ZERO).await;
    let queue = TempDir::new().unwrap();
    let files = TempDir::new().unwrap();
    let root = files.path().canonicalize().unwrap();
    let custom = root.join("Chosen");
    let docs = root.join("Documents");
    std::fs::create_dir(&docs).unwrap();
    std::fs::create_dir(&custom).unwrap();
    std::fs::write(docs.join("guide.PDF"), b"original").unwrap();
    let engine = Engine::open_organized(queue.path().to_owned(), &root, false, None).unwrap();
    for (folder, expected) in [
        (&root, docs.join("guide (1).PDF")),
        (&custom, custom.join("guide.PDF")),
    ] {
        let mut req = request(&server, folder, 1);
        req.file_name = Some("guide.PDF".into());
        let id = engine.add(req).await.unwrap().id;
        observe(&engine, &id, |d| d.state == DownloadState::Completed).await;
        assert_eq!(engine.completed_file(&id).unwrap(), expected);
        assert_eq!(std::fs::read(&expected).unwrap(), *server.data);
        std::fs::rename(&expected, expected.with_extension("moved")).unwrap();
        std::fs::write(&expected, b"another file").unwrap();
        assert!(engine.completed_file(&id).is_err());
    }
    assert_eq!(std::fs::read(docs.join("guide.PDF")).unwrap(), b"original");
}

#[tokio::test]
async fn a_category_folder_deleted_while_waiting_is_created_again() {
    let server = fixture(65536, false, Duration::ZERO).await;
    let queue = TempDir::new().unwrap();
    let files = TempDir::new().unwrap();
    let engine =
        Engine::open_organized(queue.path().to_owned(), files.path(), false, None).unwrap();
    engine.set_queue_held(true).unwrap();
    let mut req = request(&server, files.path(), 1);
    req.file_name = Some("guide.pdf".into());
    let id = engine.add(req).await.unwrap().id;
    std::fs::remove_dir(files.path().join("Documents")).unwrap();
    engine.set_queue_held(false).unwrap();
    observe(&engine, &id, |d| d.state == DownloadState::Completed).await;
    assert_eq!(
        std::fs::read(files.path().join("Documents/guide.pdf")).unwrap(),
        *server.data
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_finished_file_gets_the_access_of_any_new_file() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode();
    let dir = TempDir::new().unwrap();
    let new = dir.path().join("new");
    std::fs::write(&new, b"").unwrap();
    for ranges in [false, true] {
        let server = fixture(3 * MIB, ranges, Duration::from_millis(5)).await;
        let state = TempDir::new().unwrap();
        let engine = Engine::open(state.path().to_owned()).unwrap();
        let mut req = request(&server, dir.path(), 2);
        req.file_name = Some(format!("{ranges}.bin"));
        let id = engine.add(req).await.unwrap().id;
        observe(&engine, &id, |d| d.bytes_written > 0).await;
        let stage = dir.path().join(format!(".bododownload-{id}.part"));
        assert_eq!(mode(&stage) & 0o777, 0o600);
        observe(&engine, &id, |d| d.state == DownloadState::Completed).await;
        assert_eq!(mode(&engine.completed_file(&id).unwrap()), mode(&new));
    }
}

#[tokio::test]
async fn retry_publication_reuses_verified_private_stage_and_remembers_public_name() {
    let server = fixture(65536, false, Duration::ZERO).await;
    let queue = TempDir::new().unwrap();
    let files = TempDir::new().unwrap();
    let stages = queue.path().canonicalize().unwrap().join("downloads");
    let name = format!("{} (1).png", "p".repeat(216));
    struct Provider {
        stages: std::path::PathBuf,
        bytes: Arc<Vec<u8>>,
        name: String,
        fail: AtomicBool,
    }
    impl bododownload_engine::Publisher for Provider {
        fn publish(&self, item: &Download, path: &Path) -> std::io::Result<String> {
            assert_eq!(path.parent(), Some(self.stages.as_path()));
            assert!(Path::new(&item.directory).ends_with("Images"));
            assert_eq!(std::fs::read(path)?, *self.bytes);
            if self.fail.swap(false, Ordering::SeqCst) {
                return Err(std::io::Error::other("Storage unavailable"));
            }
            std::fs::copy(path, self.stages.parent().unwrap().join(&item.id))?;
            // The system numbers a name that already uses all of the app's length limit.
            Ok(self.name.clone())
        }

        fn open(&self, id: &str) -> std::io::Result<std::fs::File> {
            std::fs::File::open(self.stages.parent().unwrap().join(id))
        }
    }
    let publish = Arc::new(Provider {
        stages,
        bytes: server.data.clone(),
        name: name.clone(),
        fail: AtomicBool::new(true),
    });
    let engine =
        Engine::open_organized(queue.path().to_owned(), files.path(), true, Some(publish)).unwrap();
    let mut req = request(&server, files.path(), 1);
    req.file_name = Some("photo.png".into());
    let id = engine.add(req).await.unwrap().id;
    observe(&engine, &id, |d| d.state == DownloadState::Failed).await;
    assert!(engine.completed_file(&id).is_err());
    let requests = server.requests.lock().unwrap().len();
    engine.resume(&id).unwrap();
    let done = observe(&engine, &id, |d| d.state == DownloadState::Completed).await;
    assert_eq!(done.file_name, name);
    assert_eq!(server.requests.lock().unwrap().len(), requests);
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut engine.open_completed(&id).unwrap(), &mut bytes).unwrap();
    assert_eq!(bytes, *server.data);
    tokio::time::timeout(Duration::from_secs(3), async {
        while engine.has_running_transfers() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_dir(queue.path().join("downloads"))
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn going_offline_saves_ranges_and_automatically_continues_after_restart() {
    use bododownload_engine::Conditions;
    let release = CancellationToken::new();
    let fixture =
        fixture_with_timing(8 * MIB, true, Timing::HoldAfterPrefix(release.clone())).await;
    let queue = TempDir::new().unwrap();
    let destination = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();
    let online = Conditions {
        online: Some(true),
        ..Default::default()
    };
    let offline = Conditions {
        online: Some(false),
        ..online
    };
    engine.set_conditions(online).unwrap();
    let added = engine
        .add(request(&fixture, destination.path(), 2))
        .await
        .unwrap();
    observe(&engine, &added.id, |item| item.bytes_written >= MIB as u64).await;
    engine.set_conditions(offline).unwrap();
    let checkpoint = observe(&engine, &added.id, |item| {
        item.state == DownloadState::Queued
    })
    .await;
    assert!(checkpoint.bytes_written > 0);
    assert!(!engine.has_transfer_work());
    drop(engine);
    fixture.requests.lock().unwrap().clear();
    release.cancel();
    let engine = reopen(queue.path()).await;
    engine.set_conditions(offline).unwrap();
    engine.start_queued().unwrap();
    assert!(!engine.has_transfer_work());
    assert_eq!(
        engine.download(&added.id).unwrap().segments,
        checkpoint.segments
    );
    engine.set_conditions(online).unwrap();
    observe(&engine, &added.id, |item| {
        item.state == DownloadState::Completed
    })
    .await;
    let requests = fixture.requests.lock().unwrap();
    for segment in checkpoint.segments {
        assert!(requests.contains(&(
            (segment.start + segment.written) as usize,
            segment.end as usize
        )));
    }
    assert_eq!(
        std::fs::read(destination.path().join(added.file_name)).unwrap(),
        *fixture.data
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn relocation_preserves_validated_prefixes_and_manual_checksum_across_restart() {
    use sha2::{Digest, Sha256};
    let fixture = fixture(12 * MIB, true, Duration::from_millis(10)).await;
    let queue = TempDir::new().unwrap();
    let source = TempDir::new().unwrap();
    let dest = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();
    let digest = Sha256::digest(&*fixture.data).into();
    let id = engine
        .import_verified(
            request(&fixture, source.path(), 3),
            None,
            true,
            false,
            digest,
        )
        .await
        .unwrap()
        .id;
    observe(&engine, &id, |d| d.bytes_written > MIB as u64).await;
    assert!(!engine.transfer_activity(&id).unwrap().can_relocate);
    engine.pause_checked(&id, false).unwrap();
    let paused = observe(&engine, &id, |d| d.state == DownloadState::Paused).await;
    let stage = format!(".bododownload-{id}.part");
    let output = dest.path().join("transfer.bin");
    std::fs::write(&output, b"unrelated file").unwrap();
    assert!(matches!(
        engine.relocate(&id, dest.path().into()).await,
        Err(Error::NameCollision)
    ));
    assert_eq!(std::fs::read(&output).unwrap(), b"unrelated file");
    assert!(source.path().join(&stage).exists());
    std::fs::remove_file(&output).unwrap();
    // A move that was killed left its copy behind.
    std::fs::write(
        dest.path().join(format!(".bododownload-{id}.moving")),
        b"old",
    )
    .unwrap();
    engine.relocate(&id, dest.path().into()).await.unwrap();
    assert_eq!(std::fs::read_dir(dest.path()).unwrap().count(), 1);
    assert!(!source.path().join(&stage).exists());
    assert!(dest.path().join(&stage).exists());
    assert!(!output.exists());
    drop(engine);
    let engine = reopen(queue.path()).await;
    assert_eq!(engine.download(&id).unwrap().segments, paused.segments);
    assert!(engine.transfer_activity(&id).unwrap().has_checksum);
    fixture.requests.lock().unwrap().clear();
    engine.resume(&id).unwrap();
    observe(&engine, &id, |d| d.state == DownloadState::Completed).await;
    assert_eq!(std::fs::read(output).unwrap(), *fixture.data);
    for segment in paused
        .segments
        .iter()
        .filter(|s| s.written > 0 && s.start + s.written < s.end)
    {
        assert!(fixture.requests.lock().unwrap().contains(&(
            (segment.start + segment.written) as usize,
            segment.end as usize
        )));
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn relocation_succeeds_when_the_old_partial_cannot_be_deleted() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = fixture(12 * MIB, true, Duration::from_millis(10)).await;
    let queue = TempDir::new().unwrap();
    let source = TempDir::new().unwrap();
    let dest = TempDir::new().unwrap();
    let engine = Engine::open(queue.path().to_owned()).unwrap();
    let id = engine
        .add(request(&fixture, source.path(), 3))
        .await
        .unwrap()
        .id;
    observe(&engine, &id, |d| d.bytes_written > MIB as u64).await;
    engine.pause_checked(&id, false).unwrap();
    let paused = observe(&engine, &id, |d| d.state == DownloadState::Paused).await;
    let mode = |mode| {
        std::fs::set_permissions(source.path(), std::fs::Permissions::from_mode(mode)).unwrap()
    };
    mode(0o500);
    let moved = engine.relocate(&id, dest.path().into()).await;
    mode(0o700);
    moved.unwrap();
    assert_eq!(engine.download(&id).unwrap().segments, paused.segments);
    engine.resume(&id).unwrap();
    observe(&engine, &id, |d| d.state == DownloadState::Completed).await;
    assert_eq!(
        std::fs::read(dest.path().join("transfer.bin")).unwrap(),
        *fixture.data
    );
}

#[tokio::test]
async fn desktop_space_and_user_checksum_fail_before_publication() {
    let fixture = fixture(2 * MIB, false, Duration::ZERO).await;
    let dir = TempDir::new().unwrap();
    let engine = Engine::open(dir.path().join("state")).unwrap();
    let request = request(&fixture, dir.path(), 1);
    assert!(matches!(
        engine
            .import(request.clone(), Some(u64::MAX), None, false)
            .await,
        Err(Error::InsufficientSpace { .. })
    ));
    assert!(engine.list().is_empty());
    let id = engine
        .import_verified(request, None, false, false, [0; 32])
        .await
        .unwrap()
        .id;
    let failed = observe(&engine, &id, |d| d.state == DownloadState::Failed).await;
    assert_eq!(failed.error, Some(Error::DigestMismatch.to_string()));
    assert!(!dir.path().join("transfer.bin").exists());
}

#[tokio::test]
async fn a_sequential_body_keeps_downloading_until_pause_is_confirmed() {
    let fixture = fixture(6 * MIB, false, Duration::from_millis(6)).await;
    let dir = TempDir::new().unwrap();
    let engine = Engine::open(dir.path().join("state")).unwrap();
    let id = engine
        .add(request(&fixture, dir.path(), 1))
        .await
        .unwrap()
        .id;
    observe(&engine, &id, |d| d.bytes_written > 0).await;
    assert!(matches!(
        engine.pause_checked(&id, false),
        Err(Error::PauseWouldRestart)
    ));
    assert!(engine.transfer_activity(&id).unwrap().pause_would_restart);
    engine.pause_checked(&id, true).unwrap();
    let paused = observe(&engine, &id, |d| d.state == DownloadState::Paused).await;
    assert_eq!(paused.bytes_written, 0);
    assert!(!engine.transfer_activity(&id).unwrap().can_handoff);
}

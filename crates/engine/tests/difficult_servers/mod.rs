//! Servers that sign addresses, cap connections, break off or answer with another page.
use super::{observe, AddRequest, Download, DownloadState, Engine, Error, MIB};
use bododownload_engine::DownloadErrorCode;
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

const SIZE: usize = 16 * MIB;
const PAGE: &str = "<html>Sign in to continue</html>";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Behavior {
    /// Send this much of every range, then wait for the client to leave.
    Hold(usize),
    Whole,
    /// Answer every range, but close before a useful amount arrives.
    Break,
    /// Each signed address allows one range request, cut off after a quarter of the file.
    ExpiringAddress,
    /// Two ranges at a time. Refuse others and ask to wait for two minutes.
    LongDelay,
    /// Every address leads to a sign-in page.
    SignIn,
    /// The probe works, but every range gets the sign-in page at the same address.
    SignInForRanges,
    /// The same page, but compressed.
    PackedSignInForRanges,
    /// Conditional ranges get the whole file, which then turns out to be that compressed page.
    PackedSignInForFile,
    /// The first ranges break off after a quarter of the file. Then everything is the sign-in page.
    Lapse,
    UnknownTotal,
}

struct Shared {
    data: Vec<u8>,
    behavior: Mutex<Behavior>,
    signature: AtomicUsize,
    active: AtomicUsize,
    refused: AtomicBool,
    /// A redirect target learned the address of the original link.
    referred: AtomicBool,
    /// The address and range of every conditional request.
    ranges: Mutex<Vec<(String, usize, usize)>>,
}

struct Origin {
    url: String,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

impl Drop for Origin {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Origin {
    async fn start(behavior: Behavior) -> Self {
        let shared = Arc::new(Shared {
            data: (0..SIZE).map(|index| (index % 249) as u8).collect(),
            behavior: Mutex::new(behavior),
            signature: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            refused: AtomicBool::new(false),
            referred: AtomicBool::new(false),
            ranges: Mutex::default(),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        // Every download starts from a link that redirects to a newly signed address.
        let url = format!("http://{}/link", listener.local_addr().unwrap());
        let state = shared.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let state = state.clone();
                tokio::spawn(async move {
                    let _ = state.respond(stream).await;
                });
            }
        });
        Self { url, shared, task }
    }

    fn set(&self, behavior: Behavior) {
        *self.shared.behavior.lock().unwrap() = behavior;
    }

    fn take_ranges(&self) -> Vec<(String, usize, usize)> {
        std::mem::take(&mut self.shared.ranges.lock().unwrap())
    }

    async fn add(&self, engine: &Engine, directory: &Path, connections: usize) -> String {
        engine
            .add(AddRequest {
                url: self.url.clone(),
                directory: directory.to_str().unwrap().into(),
                file_name: Some("file.bin".into()),
                connections: Some(connections),
            })
            .await
            .unwrap()
            .id
    }
}

impl Shared {
    async fn respond(&self, mut stream: TcpStream) -> std::io::Result<()> {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await?);
        }
        let head = String::from_utf8(head).unwrap().to_ascii_lowercase();
        let path = head.split_whitespace().nth(1).unwrap().to_owned();
        let behavior = *self.behavior.lock().unwrap();
        if path == "/link" {
            let to = if behavior == Behavior::SignIn {
                "/login".to_owned()
            } else {
                let number = self.signature.fetch_add(1, Ordering::Relaxed);
                format!("/file?signature={number}")
            };
            let reply = format!(
                "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            return stream.write_all(reply.as_bytes()).await;
        }
        if head.contains("\nreferer:") {
            self.referred.store(true, Ordering::Release);
        }
        let conditional = head.contains("if-range:");
        let whole = behavior == Behavior::PackedSignInForFile;
        let packed = whole || behavior == Behavior::PackedSignInForRanges;
        let lapsed = behavior == Behavior::Lapse && self.refused.load(Ordering::Acquire);
        if path == "/login"
            || lapsed
            || (whole && !head.contains("\nrange:"))
            || (conditional && !whole && (packed || behavior == Behavior::SignInForRanges))
        {
            let encoding = if packed {
                "Content-Encoding: gzip\r\n"
            } else {
                ""
            };
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n{encoding}Content-Length: {}\r\nConnection: close\r\n\r\n{PAGE}",
                PAGE.len()
            );
            return stream.write_all(reply.as_bytes()).await;
        }
        if whole && conditional {
            let reply = "HTTP/1.1 200 OK\r\nETag: \"one\"\r\nConnection: close\r\n\r\n";
            return stream.write_all(reply.as_bytes()).await;
        }
        let range = head
            .lines()
            .find_map(|line| line.strip_prefix("range: bytes="))
            .map(|range| {
                let (start, end) = range.split_once('-').unwrap();
                (
                    start.parse::<usize>().unwrap(),
                    end.parse::<usize>().unwrap() + 1,
                )
            });
        let Some((start, end)) = range else {
            let reply =
                format!("HTTP/1.1 200 OK\r\nContent-Length: {SIZE}\r\nConnection: close\r\n\r\n");
            stream.write_all(reply.as_bytes()).await?;
            return stream.write_all(&self.data).await;
        };
        if behavior == Behavior::UnknownTotal {
            return stream
                .write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-0/*\r\nETag: \"one\"\r\nContent-Length: 1\r\nConnection: close\r\n\r\nx")
                .await;
        }
        let used = if conditional {
            let mut ranges = self.ranges.lock().unwrap();
            ranges.push((path.clone(), start, end));
            ranges
                .iter()
                .filter(|(address, ..)| *address == path)
                .count()
        } else {
            0
        };
        if behavior == Behavior::ExpiringAddress && used > 1 {
            return stream
                .write_all(
                    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
        }
        if conditional
            && behavior == Behavior::LongDelay
            && self.active.fetch_add(1, Ordering::AcqRel) >= 2
        {
            self.active.fetch_sub(1, Ordering::AcqRel);
            self.refused.store(true, Ordering::Release);
            return stream
                .write_all(b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 120\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
        }
        let head = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{SIZE}\r\nContent-Length: {}\r\nETag: \"one\"\r\nConnection: close\r\n\r\n",
            end - 1,
            end - start
        );
        stream.write_all(head.as_bytes()).await?;
        let body = &self.data[start..end];
        if !conditional {
            return stream.write_all(body).await;
        }
        match behavior {
            Behavior::Hold(prefix) => {
                stream.write_all(&body[..prefix.min(body.len())]).await?;
                let _ = stream.read_u8().await;
            }
            Behavior::Break => stream.write_all(&body[..10_000]).await?,
            Behavior::ExpiringAddress => {
                stream.write_all(&body[..body.len().min(SIZE / 4)]).await?;
            }
            Behavior::Lapse => {
                stream.write_all(&body[..body.len().min(SIZE / 4)]).await?;
                self.refused.store(true, Ordering::Release);
            }
            Behavior::LongDelay => {
                // Keep both accepted ranges busy until the others have been refused.
                while !self.refused.load(Ordering::Acquire) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                let result = stream.write_all(body).await;
                self.active.fetch_sub(1, Ordering::AcqRel);
                result?;
            }
            _ => stream.write_all(body).await?,
        }
        stream.shutdown().await
    }
}

/// Unlike `observe`, a failure is the outcome that some of these tests wait for.
async fn ended(engine: &Engine, id: &str) -> Download {
    observe(engine, id, |item| {
        matches!(item.state, DownloadState::Completed | DownloadState::Failed)
    })
    .await
}

async fn paused_with_progress(origin: &Origin, directory: &Path) -> (Engine, Download) {
    let engine = Engine::open(directory.join("state")).unwrap();
    let id = origin.add(&engine, directory, 2).await;
    observe(&engine, &id, |item| {
        item.segments.len() == 2
            && item
                .segments
                .iter()
                .all(|part| part.written >= MIB as u64 / 2)
    })
    .await;
    engine.pause(&id).unwrap();
    let paused = observe(&engine, &id, |item| item.state == DownloadState::Paused).await;
    origin.take_ranges();
    (engine, paused)
}

fn assert_saved(origin: &Origin, directory: &Path) {
    assert!(!origin.shared.referred.load(Ordering::Acquire));
    assert!(std::fs::read(directory.join("file.bin")).unwrap() == origin.shared.data);
}

#[tokio::test]
async fn a_newly_signed_address_keeps_the_saved_ranges() {
    let origin = Origin::start(Behavior::Hold(MIB)).await;
    let directory = TempDir::new().unwrap();
    let (engine, paused) = paused_with_progress(&origin, directory.path()).await;
    origin.set(Behavior::Whole);
    engine.resume(&paused.id).unwrap();
    let done = ended(&engine, &paused.id).await;
    assert_eq!(done.state, DownloadState::Completed, "{:?}", done.error);
    assert_saved(&origin, directory.path());
    let mut requested: Vec<_> = origin
        .take_ranges()
        .into_iter()
        .map(|(_, start, end)| (start as u64, end as u64))
        .collect();
    requested.sort_unstable();
    let missing: Vec<_> = paused
        .segments
        .iter()
        .map(|part| (part.start + part.written, part.end))
        .collect();
    assert_eq!(requested, missing);
}

#[tokio::test]
async fn an_address_that_expires_during_the_transfer_is_renewed_from_the_link() {
    let origin = Origin::start(Behavior::ExpiringAddress).await;
    let directory = TempDir::new().unwrap();
    let engine = Engine::open(directory.path().join("state")).unwrap();
    let id = origin.add(&engine, directory.path(), 1).await;
    let done = ended(&engine, &id).await;
    assert_eq!(done.state, DownloadState::Completed, "{:?}", done.error);
    assert_saved(&origin, directory.path());
    let addresses: std::collections::HashSet<_> =
        origin.take_ranges().into_iter().map(|r| r.0).collect();
    assert!(addresses.len() >= 4, "{addresses:?}");
}

#[tokio::test]
async fn a_sign_in_page_never_replaces_a_partial_file() {
    let origin = Origin::start(Behavior::Hold(MIB)).await;
    let directory = TempDir::new().unwrap();
    let (engine, paused) = paused_with_progress(&origin, directory.path()).await;
    for page in [
        Behavior::SignIn,
        Behavior::SignInForRanges,
        Behavior::PackedSignInForRanges,
        Behavior::PackedSignInForFile,
    ] {
        origin.set(page);
        engine.resume(&paused.id).unwrap();
        let failed = ended(&engine, &paused.id).await;
        assert_eq!(failed.state, DownloadState::Failed, "{page:?}");
        assert_eq!(failed.bytes_written, paused.bytes_written, "{page:?}");
        assert_eq!(failed.segments, paused.segments, "{page:?}");
        assert_eq!(
            failed.error_code,
            Some(DownloadErrorCode::LinkRefreshRequired)
        );
        assert!(failed.error.unwrap().contains("Saved progress was kept"));
        assert!(!directory.path().join("file.bin").exists());
    }
    origin.set(Behavior::Whole);
    engine.resume(&paused.id).unwrap();
    let done = ended(&engine, &paused.id).await;
    assert_eq!(done.state, DownloadState::Completed, "{:?}", done.error);
    assert_saved(&origin, directory.path());
}

#[tokio::test]
async fn a_sign_in_page_never_replaces_what_a_previewed_link_saved() {
    let mut origin = Origin::start(Behavior::Lapse).await;
    // Only a link without a redirect can start from its preview.
    origin.url = origin.url.replace("/link", "/file");
    let directory = TempDir::new().unwrap();
    let engine = Engine::open(directory.path().join("state")).unwrap();
    engine.probe_link(&origin.url).await.unwrap();
    let id = origin.add(&engine, directory.path(), 1).await;
    let failed = ended(&engine, &id).await;
    assert_eq!(failed.state, DownloadState::Failed);
    assert!(failed.bytes_written >= SIZE as u64 / 8, "{failed:?}");
    assert!(!directory.path().join("file.bin").exists());
    origin.set(Behavior::Whole);
    origin.take_ranges();
    engine.resume(&id).unwrap();
    let done = ended(&engine, &id).await;
    assert_eq!(done.state, DownloadState::Completed, "{:?}", done.error);
    assert_saved(&origin, directory.path());
    let starts = origin.take_ranges().into_iter().map(|range| range.1);
    assert!(starts.min().unwrap() >= SIZE / 8, "the saved part was used");
}

#[tokio::test]
async fn a_server_that_answers_but_sends_nothing_uses_up_the_retries() {
    let origin = Origin::start(Behavior::Break).await;
    let directory = TempDir::new().unwrap();
    let engine = Engine::open(directory.path().join("state")).unwrap();
    let id = origin.add(&engine, directory.path(), 1).await;
    let failed = ended(&engine, &id).await;
    assert_eq!(failed.state, DownloadState::Failed);
    assert_eq!(origin.take_ranges().len(), 4);
}

#[tokio::test]
async fn a_long_delay_for_extra_connections_does_not_stop_the_accepted_ones() {
    let origin = Origin::start(Behavior::LongDelay).await;
    let directory = TempDir::new().unwrap();
    let engine = Engine::open(directory.path().join("state")).unwrap();
    let id = origin.add(&engine, directory.path(), 4).await;
    let done = ended(&engine, &id).await;
    assert_eq!(done.state, DownloadState::Completed, "{:?}", done.error);
    assert!(origin.shared.refused.load(Ordering::Acquire));
    assert_saved(&origin, directory.path());
}

#[tokio::test]
async fn a_range_without_a_total_size_falls_back_to_the_whole_file() {
    let origin = Origin::start(Behavior::UnknownTotal).await;
    let directory = TempDir::new().unwrap();
    let engine = Engine::open(directory.path().join("state")).unwrap();
    let probe = engine.probe_link(&origin.url).await.unwrap();
    assert_eq!((probe.total_bytes, probe.resumable), (None, false));
    let id = origin.add(&engine, directory.path(), 4).await;
    let done = ended(&engine, &id).await;
    assert_eq!(done.state, DownloadState::Completed, "{:?}", done.error);
    assert_saved(&origin, directory.path());
}

#[tokio::test]
async fn publishing_through_the_system_needs_room_for_a_second_copy() {
    struct Unused;
    impl bododownload_engine::Publisher for Unused {
        fn publish(&self, _: &Download, _: &Path) -> std::io::Result<String> {
            unreachable!("the file cannot fit")
        }
        fn open(&self, _: &str) -> std::io::Result<std::fs::File> {
            unreachable!("nothing was published")
        }
    }
    let state = TempDir::new().unwrap();
    let files = TempDir::new().unwrap();
    // One copy fits, but the partial file and the finished one do not.
    let size = fs2::available_space(state.path()).unwrap() / 4 * 3;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/large.bin", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n");
            stream.write_all(head.as_bytes()).await.unwrap();
            let _ = stream.read_to_end(&mut Vec::new()).await;
        }
    });
    let engine = Engine::open_organized(
        state.path().to_owned(),
        files.path(),
        true,
        Some(Arc::new(Unused)),
    )
    .unwrap();
    let id = engine
        .add(AddRequest {
            url,
            directory: files.path().to_str().unwrap().into(),
            file_name: None,
            connections: None,
        })
        .await
        .unwrap()
        .id;
    let failed = ended(&engine, &id).await;
    server.abort();
    let error = failed.error.unwrap_or_default();
    assert!(error.starts_with("Not enough disk space"), "{error}");
}

#[cfg(not(target_os = "android"))]
#[tokio::test]
async fn a_finished_file_is_marked_before_it_gets_its_name() {
    fn mark(path: &Path) {
        assert!(!path.with_file_name("file.bin").exists());
        let note = path.with_file_name("marked");
        std::fs::write(note, path.file_name().unwrap().as_encoded_bytes()).unwrap();
    }
    let origin = Origin::start(Behavior::Whole).await;
    let directory = TempDir::new().unwrap();
    let engine = Engine::open(directory.path().join("state")).unwrap();
    engine.mark_finished_files(mark);
    let id = origin.add(&engine, directory.path(), 1).await;
    let done = ended(&engine, &id).await;
    assert_eq!(done.state, DownloadState::Completed, "{:?}", done.error);
    assert_saved(&origin, directory.path());
    let marked = std::fs::read_to_string(directory.path().join("marked")).unwrap();
    assert_eq!(marked, format!(".bododownload-{id}.part"));
}

/// Answer with a web page at every path. Only `/attachment` asks the browser to save it.
async fn send_page(mut stream: TcpStream) -> std::io::Result<()> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await?);
    }
    let head = String::from_utf8(head).unwrap().to_ascii_lowercase();
    let range = head
        .lines()
        .find_map(|line| line.strip_prefix("range: bytes="))
        .filter(|_| head.starts_with("get /ranges "));
    let (status, labels, body) = if let Some((start, end)) = range.and_then(|r| r.split_once('-')) {
        let body = &PAGE[start.parse::<usize>().unwrap()..=end.parse::<usize>().unwrap()];
        let labels = format!(
            "Content-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nETag: \"page\"\r\n",
            PAGE.len(),
            body.len()
        );
        ("206 Partial Content", labels, body)
    } else if head.starts_with("get /attachment ") {
        let labels = "Content-Disposition: attachment; filename=report.csv\r\n";
        ("200 OK", labels.to_owned(), PAGE)
    } else if head.starts_with("get /sized ") {
        let labels = format!("Content-Length: {}\r\n", PAGE.len());
        ("200 OK", labels, PAGE)
    } else {
        ("200 OK", String::new(), PAGE)
    };
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n{labels}Connection: close\r\n\r\n{body}"
    );
    stream.write_all(reply.as_bytes()).await?;
    stream.shutdown().await
}

#[tokio::test]
async fn a_captured_download_never_saves_a_web_page_in_place_of_the_file() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let origin = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(send_page(stream));
        }
    });
    let directory = TempDir::new().unwrap();
    let engine = Engine::open(directory.path().join("state")).unwrap();
    let request = |path: &str, name: &str| AddRequest {
        url: format!("http://{address}/{path}"),
        directory: directory.path().to_str().unwrap().into(),
        file_name: Some(name.into()),
        connections: Some(2),
    };
    let size = Some(PAGE.len() as u64);
    for (path, name, length, saved) in [
        ("page", "report.csv", None, false),
        ("sized", "report.csv", None, false),
        ("ranges", "report.csv", None, false),
        // The browser got the same page, or was told to save it.
        ("sized", "report.csv", size, true),
        ("ranges", "report.csv", size, true),
        ("attachment", "report.csv", None, true),
        ("page", "Article.HTML", None, true),
    ] {
        let added = engine
            .import_captured(request(path, name), length, true, true)
            .await
            .unwrap();
        let item = ended(&engine, &added.id).await;
        let file = directory.path().join(&item.file_name);
        assert_eq!(file.exists(), saved, "{path} {name}: {:?}", item.error);
        if !saved {
            assert_eq!(item.error, Some(Error::WebPage.to_string()));
            assert_eq!(item.bytes_written, 0);
        }
    }
    // Someone who pastes a link to a page wants the page.
    let added = engine.add(request("page", "pasted.csv")).await.unwrap();
    let item = ended(&engine, &added.id).await;
    assert_eq!(item.state, DownloadState::Completed, "{:?}", item.error);
    origin.abort();
}

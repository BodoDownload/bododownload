//! A window that closes and opens again around one queue, against a real local server.
use super::*;
use bododownload_engine::{AddRequest, Download};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Mutex,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const HALF: usize = 256 * 1024;

#[derive(Default)]
struct Phone {
    offline: AtomicBool,
    shown: Mutex<Vec<Status>>,
    finished: Mutex<Vec<String>>,
}

impl System for Phone {
    fn conditions(&self) -> Conditions {
        Conditions {
            online: Some(!self.offline.load(Ordering::Relaxed)),
            ..Default::default()
        }
    }
    fn show(&self, status: Status) {
        self.shown.lock().unwrap().push(status);
    }
    fn finished(&self, title: &str, file_name: &str) {
        let notice = format!("{title}: {file_name}");
        self.finished.lock().unwrap().push(notice);
    }
}

struct Rig {
    phone: Arc<Phone>,
    engine: Engine,
    background: Background,
    origin: String,
    /// Requests for a whole file. Starting one over would count twice.
    requests: Arc<AtomicUsize>,
    release: watch::Sender<bool>,
    root: tempfile::TempDir,
}

impl Rig {
    /// The server cannot resume, and holds back the second half of each file until released.
    async fn new() -> Self {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        let (release, gate) = watch::channel(false);
        let requests = Arc::new(AtomicUsize::new(0));
        let count = requests.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = server.accept().await {
                let (mut gate, count) = (gate.clone(), count.clone());
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    while !request.ends_with(b"\r\n\r\n") {
                        request.push(stream.read_u8().await?);
                    }
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        2 * HALF
                    );
                    stream.write_all(head.as_bytes()).await?;
                    count.fetch_add(1, Ordering::Relaxed);
                    stream.write_all(&[b'a'; HALF]).await?;
                    let _ = gate.wait_for(|open| *open).await;
                    stream.write_all(&[b'b'; HALF]).await
                });
            }
        });
        let root = tempfile::tempdir().unwrap();
        let engine = Engine::open(root.path().join("state")).unwrap();
        let phone = Arc::new(Phone::default());
        engine.set_conditions(phone.conditions()).unwrap();
        let background = Background::start(engine.clone(), phone.clone());
        Self {
            phone,
            engine,
            background,
            origin,
            requests,
            release,
            root,
        }
    }

    async fn add(&self, name: &str) -> Download {
        let request = AddRequest {
            url: format!("{}/{name}", self.origin),
            directory: self.root.path().to_string_lossy().into_owned(),
            file_name: Some(name.into()),
            connections: Some(1),
        };
        let download = self.engine.add(request).await.unwrap();
        self.background.refresh();
        download
    }

    fn state(&self, download: &Download) -> DownloadState {
        self.engine.download(&download.id).unwrap().state
    }

    async fn receiving(&self, download: &Download) {
        until("the first half", || {
            self.engine.download(&download.id).unwrap().bytes_written >= HALF as u64
        })
        .await;
    }

    async fn shows(&self, status: Status) {
        until(&format!("{status:?}"), || {
            self.phone.shown.lock().unwrap().last() == Some(&status)
        })
        .await;
    }
}

async fn until(what: &str, done: impl Fn() -> bool) {
    let wait = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    if tokio::time::timeout(Duration::from_secs(15), wait)
        .await
        .is_err()
    {
        panic!("timed out waiting for {what}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_finishes_after_the_app_is_swiped_away() {
    let rig = Rig::new().await;
    let download = rig.add("movie.bin").await;
    rig.receiving(&download).await;
    rig.shows(Status::Downloading).await;
    let requests = rig.requests.load(Ordering::Relaxed);

    rig.background.detach();
    // Longer than one look at the queue, so a supervisor that gives up would be caught.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(rig.state(&download), DownloadState::Downloading);
    assert_eq!(*rig.phone.shown.lock().unwrap(), [Status::Downloading]);

    rig.release.send_replace(true);
    rig.shows(Status::Idle).await;
    let saved = std::fs::read(rig.root.path().join("movie.bin")).unwrap();
    assert_eq!(saved, [[b'a'; HALF], [b'b'; HALF]].concat());
    assert_eq!(rig.requests.load(Ordering::Relaxed), requests);
    assert_eq!(
        *rig.phone.finished.lock().unwrap(),
        ["Download finished: movie.bin"]
    );
    // The service is gone, so nothing may start until a window opens.
    until("the queue to rest", || rig.engine.dispatch_suspended()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_the_app_again_continues_on_the_running_queue() {
    let rig = Rig::new().await;
    let download = rig.add("movie.bin").await;
    rig.receiving(&download).await;
    let requests = rig.requests.load(Ordering::Relaxed);
    // Android can also open the new window before it destroys the old one.
    let next = rig.background.attach();
    rig.background.detach();
    rig.background.detach();
    let again = rig.background.attach();
    assert_eq!(next.list().len(), 1);
    assert_eq!(
        again.download(&download.id).unwrap().state,
        DownloadState::Downloading
    );
    rig.release.send_replace(true);
    until("the file", || {
        rig.state(&download) == DownloadState::Completed
    })
    .await;
    assert_eq!(rig.requests.load(Ordering::Relaxed), requests);
    assert!(!rig.engine.dispatch_suspended());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_queue_rests_until_a_window_opens() {
    let rig = Rig::new().await;
    rig.background.detach();
    until("the queue to rest", || rig.engine.dispatch_suspended()).await;
    assert!(rig.phone.shown.lock().unwrap().is_empty());

    // A link that was still being read when the window closed is kept, not started.
    let late = rig.add("late.bin").await;
    let requests = rig.requests.load(Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.state(&late), DownloadState::Queued);
    assert_eq!(rig.requests.load(Ordering::Relaxed), requests);

    rig.background.attach();
    rig.receiving(&late).await;
    rig.shows(Status::Downloading).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_network_that_returns_continues_a_download_without_a_window() {
    let rig = Rig::new().await;
    let download = rig.add("movie.bin").await;
    rig.receiving(&download).await;
    rig.background.detach();
    rig.phone.offline.store(true, Ordering::Relaxed);
    rig.shows(Status::Waiting).await;
    assert_eq!(rig.state(&download), DownloadState::Queued);
    rig.phone.offline.store(false, Ordering::Relaxed);
    rig.shows(Status::Downloading).await;
    rig.release.send_replace(true);
    until("the file", || {
        rig.state(&download) == DownloadState::Completed
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_daily_time_limit_pauses_every_download() {
    let rig = Rig::new().await;
    rig.engine.set_max_active(1).unwrap();
    let running = rig.add("running.bin").await;
    rig.receiving(&running).await;
    let queued = rig.add("queued.bin").await;
    rig.background.detach();
    rig.background.pause_all();
    rig.shows(Status::Idle).await;
    assert_eq!(rig.state(&running), DownloadState::Paused);
    assert_eq!(rig.state(&queued), DownloadState::Paused);
}

#[test]
fn the_service_survives_a_short_network_drop() {
    let start = Instant::now();
    let mut idle = None;
    assert!(service_wanted(true, true, &mut idle, start));
    assert!(service_wanted(false, true, &mut idle, start));
    let end = start + SERVICE_WAIT;
    let last = end - Duration::from_secs(1);
    assert!(service_wanted(false, true, &mut idle, last));
    assert!(!service_wanted(false, true, &mut idle, end));
    // A download that ran again earns another wait.
    assert!(service_wanted(true, true, &mut idle, end));
    assert!(service_wanted(false, true, &mut idle, end));
    // Paused and finished downloads need no service.
    assert!(!service_wanted(false, false, &mut idle, end));
}

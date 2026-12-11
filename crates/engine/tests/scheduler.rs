use bododownload_engine::{AddRequest, DownloadState, Engine, Error, QueueMove, Settings};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

struct Started {
    path: String,
    finish: oneshot::Sender<()>,
}

struct Origin {
    url: String,
    inbound: mpsc::UnboundedReceiver<Started>,
    listener: JoinHandle<()>,
}

impl Origin {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (outbound, inbound) = mpsc::unbounded_channel();
        let listener = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(respond(stream, outbound.clone()));
            }
        });
        Self {
            url,
            inbound,
            listener,
        }
    }

    async fn next(&mut self) -> Started {
        timeout(Duration::from_secs(5), self.inbound.recv())
            .await
            .expect("no download reached the origin")
            .expect("origin stopped")
    }

    async fn assert_quiet(&mut self) {
        assert!(timeout(Duration::from_millis(100), self.inbound.recv())
            .await
            .is_err());
    }

    async fn add(&self, engine: &Engine, directory: &Path, name: &str) -> String {
        engine
            .add(AddRequest {
                url: format!("{}/{}", self.url, name),
                directory: directory.to_str().unwrap().into(),
                file_name: None,
                connections: Some(1),
            })
            .await
            .unwrap()
            .id
    }
}

impl Drop for Origin {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

async fn respond(mut stream: TcpStream, outbound: mpsc::UnboundedSender<Started>) {
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        headers.push(stream.read_u8().await.unwrap());
    }
    let request = std::str::from_utf8(&headers).unwrap();
    let path = request.split_whitespace().nth(1).unwrap().to_owned();
    let (finish, gate) = oneshot::channel();
    let Ok(()) = outbound.send(Started { path, finish }) else {
        return;
    };
    let response = b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nConnection: close\r\n\r\n";
    stream.write_all(response).await.unwrap();
    if gate.await.is_ok() {
        stream.write_all(b"x").await.unwrap();
        stream.shutdown().await.unwrap();
    }
}

async fn wait_for_state(engine: &Engine, id: &str, state: DownloadState) {
    timeout(Duration::from_secs(5), async {
        loop {
            let item = engine.download(id).unwrap();
            if item.state == state {
                return;
            }
            assert_ne!(item.state, DownloadState::Failed, "{:?}", item.error);
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("download never reached the expected state");
}

#[tokio::test]
async fn waiting_order_and_hold_survive_restart_and_control_actual_request_order() {
    let mut origin = Origin::start().await;
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");
    let engine = Engine::open(state.clone()).unwrap();
    assert_eq!(engine.settings(), Settings::default());
    engine.set_max_active(1).unwrap();
    engine.set_queue_held(true).unwrap();
    engine.set_speed_limit(Some(1_000_000)).unwrap();
    let first = origin.add(&engine, scratch.path(), "first").await;
    let second = origin.add(&engine, scratch.path(), "second").await;
    let third = origin.add(&engine, scratch.path(), "third").await;
    let front = serde_json::from_value::<QueueMove>(serde_json::json!("front")).unwrap();
    let moved = engine.move_download(&third, front).unwrap();
    assert_eq!(
        moved
            .iter()
            .map(|download| download.id.as_str())
            .collect::<Vec<_>>(),
        [third.as_str(), first.as_str(), second.as_str()]
    );
    engine.move_download(&second, QueueMove::Index(1)).unwrap();
    assert!(matches!(
        engine.move_download(&second, QueueMove::Index(3)),
        Err(Error::InvalidQueuePosition)
    ));
    assert!(!engine.has_transfer_work());
    origin.assert_quiet().await;
    drop(engine);

    let engine = Engine::open(state).unwrap();
    assert_eq!(engine.settings().max_active, 1);
    assert!(engine.settings().queue_held);
    assert_eq!(
        engine.settings().speed_limit_bytes_per_second,
        Some(1_000_000)
    );
    let restored = engine.list();
    assert_eq!(
        restored
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        [third.as_str(), second.as_str(), first.as_str()]
    );
    engine.start_queued().unwrap();
    assert_eq!(engine.pause(&first).unwrap().state, DownloadState::Paused);
    assert_eq!(engine.resume(&first).unwrap().state, DownloadState::Queued);
    assert_eq!(
        engine.cancel(&first).unwrap().state,
        DownloadState::Canceled
    );
    engine.suspend_dispatch();
    engine.set_queue_held(false).unwrap();
    origin.assert_quiet().await;
    engine.resume_dispatch();

    let incoming = origin.next().await;
    assert_eq!(incoming.path, "/third");
    engine.set_queue_held(true).unwrap();
    assert!(engine.has_transfer_work());
    incoming.finish.send(()).unwrap();
    wait_for_state(&engine, &third, DownloadState::Completed).await;
    assert_eq!(
        engine.download(&second).unwrap().state,
        DownloadState::Queued
    );
    origin.assert_quiet().await;
    assert!(!engine.has_transfer_work());

    engine.set_queue_held(false).unwrap();
    let incoming = origin.next().await;
    assert_eq!(incoming.path, "/second");
    incoming.finish.send(()).unwrap();
    wait_for_state(&engine, &second, DownloadState::Completed).await;
}

#[tokio::test]
async fn changing_the_active_limit_drains_existing_workers_then_fills_extra_slots() {
    let mut origin = Origin::start().await;
    let scratch = tempfile::tempdir().unwrap();
    let engine = Engine::open(scratch.path().join("state")).unwrap();
    engine.set_max_active(2).unwrap();
    engine.set_queue_held(true).unwrap();
    let first = origin.add(&engine, scratch.path(), "first").await;
    let second = origin.add(&engine, scratch.path(), "second").await;
    let third = origin.add(&engine, scratch.path(), "third").await;
    for invalid in [0, 21] {
        assert!(matches!(
            engine.set_max_active(invalid),
            Err(Error::InvalidActiveCount)
        ));
    }
    assert_eq!(engine.settings().max_active, 2);

    engine.set_queue_held(false).unwrap();
    let a = origin.next().await;
    let b = origin.next().await;
    let (a, b) = if a.path == "/first" { (a, b) } else { (b, a) };
    assert_eq!(a.path, "/first");
    assert_eq!(b.path, "/second");
    assert_eq!(
        engine.download(&third).unwrap().state,
        DownloadState::Queued
    );

    engine.set_max_active(1).unwrap();
    a.finish.send(()).unwrap();
    wait_for_state(&engine, &first, DownloadState::Completed).await;
    origin.assert_quiet().await;
    assert_eq!(
        engine.download(&third).unwrap().state,
        DownloadState::Queued
    );

    engine.set_max_active(2).unwrap();
    let c = origin.next().await;
    assert_eq!(c.path, "/third");
    c.finish.send(()).unwrap();
    b.finish.send(()).unwrap();
    wait_for_state(&engine, &second, DownloadState::Completed).await;
    wait_for_state(&engine, &third, DownloadState::Completed).await;
}

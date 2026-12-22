use bododownload_engine::{
    AddRequest, Conditions, DownloadState, Engine, Error, QueueMove, Settings, TransferPolicy,
};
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

#[tokio::test]
async fn an_overnight_schedule_waits_for_verified_wifi_and_power_after_restart() {
    let mut origin = Origin::start().await;
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");
    let engine = Engine::open(state.clone()).unwrap();
    let policy = TransferPolicy {
        start_minute: Some(22 * 60),
        end_minute: Some(6 * 60),
        wifi_only: true,
        charging_only: true,
    };
    engine.set_transfer_policy(policy).unwrap();
    for end_minute in [None, Some(1440), policy.start_minute] {
        assert!(matches!(
            engine.set_transfer_policy(TransferPolicy {
                end_minute,
                ..policy
            }),
            Err(Error::InvalidSchedule)
        ));
    }
    let id = origin.add(&engine, scratch.path(), "night").await;
    assert!(!engine.has_transfer_work());
    drop(engine);
    let engine = Engine::open(state).unwrap();
    assert_eq!(engine.transfer_policy(), policy);
    engine.start_queued().unwrap();
    assert_eq!(engine.waiting_reason(), Some("Waiting for Wi-Fi"));
    let mut c = Conditions {
        online: Some(true),
        wifi: Some(true),
        ..Default::default()
    };
    engine.set_conditions(c).unwrap();
    assert_eq!(engine.waiting_reason(), Some("Waiting for power"));
    c.charging = Some(true);
    for minute in [6 * 60, 22 * 60 - 1] {
        c.minute = minute;
        engine.set_conditions(c).unwrap();
        assert_eq!(engine.waiting_reason(), Some("Outside download hours"));
    }
    origin.assert_quiet().await;
    c.minute = 22 * 60;
    engine.set_conditions(c).unwrap();
    let first = origin.next().await;
    wait_for_state(&engine, &id, DownloadState::Downloading).await;
    c.wifi = Some(false);
    engine.set_conditions(c).unwrap();
    wait_for_state(&engine, &id, DownloadState::Queued).await;
    drop(first);
    engine.set_queue_held(true).unwrap();
    c.minute = 59;
    c.wifi = Some(true);
    engine.set_conditions(c).unwrap();
    assert_eq!(engine.waiting_reason(), None);
    origin.assert_quiet().await;
    engine.set_queue_held(false).unwrap();
    origin.next().await.finish.send(()).unwrap();
    wait_for_state(&engine, &id, DownloadState::Completed).await;
}

#[tokio::test]
async fn changing_conditions_never_undo_manual_pause_or_cancel() {
    let mut origin = Origin::start().await;
    let scratch = tempfile::tempdir().unwrap();
    let engine = Engine::open(scratch.path().join("state")).unwrap();
    let mut c = Conditions {
        online: Some(true),
        minute: 60,
        ..Default::default()
    };
    engine.set_conditions(c).unwrap();
    let first = origin.add(&engine, scratch.path(), "first").await;
    let second = origin.add(&engine, scratch.path(), "second").await;
    let _a = origin.next().await;
    let _b = origin.next().await;
    wait_for_state(&engine, &first, DownloadState::Downloading).await;
    wait_for_state(&engine, &second, DownloadState::Downloading).await;
    // Neither worker can finish the policy stop before the manual commands.
    engine
        .set_transfer_policy(TransferPolicy {
            start_minute: Some(10),
            end_minute: Some(60),
            ..Default::default()
        })
        .unwrap();
    engine.pause(&first).unwrap();
    engine.cancel(&second).unwrap();
    wait_for_state(&engine, &first, DownloadState::Paused).await;
    c.minute = 10;
    engine.set_conditions(c).unwrap();
    assert_eq!(engine.waiting_reason(), None);
    origin.assert_quiet().await;
    assert_eq!(
        engine.download(&first).unwrap().state,
        DownloadState::Paused
    );
    assert_eq!(
        engine.download(&second).unwrap().state,
        DownloadState::Canceled
    );
}

#[tokio::test]
async fn exhausted_http_retries_free_the_slot_and_reconnect_skips_the_cooldown() {
    let mut origin = Origin::start().await;
    let scratch = tempfile::tempdir().unwrap();
    let engine = Engine::open(scratch.path().join("state")).unwrap();
    engine.set_max_active(1).unwrap();
    let mut c = Conditions {
        online: Some(true),
        ..Default::default()
    };
    engine.set_conditions(c).unwrap();
    let mut events = engine.transfer_events();
    let mut wake = engine.recovery_notifications();
    let first = origin.add(&engine, scratch.path(), "broken").await;
    let second = origin.add(&engine, scratch.path(), "next").await;
    for _ in 0..4 {
        let broken = origin.next().await;
        assert_eq!(broken.path, "/broken");
        drop(broken); // Response promised a byte but closed without sending it.
    }
    let other = origin.next().await;
    assert_eq!(other.path, "/next");
    assert!(wake.has_changed().unwrap());
    wake.borrow_and_update();
    assert_eq!(
        engine.download(&first).unwrap().state,
        DownloadState::Queued
    );
    assert!(events.try_recv().is_err());
    other.finish.send(()).unwrap();
    wait_for_state(&engine, &second, DownloadState::Completed).await;
    origin.assert_quiet().await;
    c.online = Some(false);
    engine.set_conditions(c).unwrap();
    assert_eq!(engine.waiting_reason(), Some("Waiting for network"));
    c.online = Some(true);
    engine.set_conditions(c).unwrap();
    let retry = origin.next().await;
    assert_eq!(retry.path, "/broken");
    assert!(wake.has_changed().unwrap());
    retry.finish.send(()).unwrap();
    wait_for_state(&engine, &first, DownloadState::Completed).await;
}

#[tokio::test]
async fn downloads_stopped_by_conditions_go_on_before_new_ones_start() {
    let mut origin = Origin::start().await;
    let scratch = tempfile::tempdir().unwrap();
    let engine = Engine::open(scratch.path().join("state")).unwrap();
    engine.set_max_active(3).unwrap();
    let conditions = |online| Conditions {
        online: Some(online),
        ..Default::default()
    };
    engine.set_conditions(conditions(true)).unwrap();
    let mut started = vec![];
    for name in ["first", "second", "third"] {
        started.push(origin.add(&engine, scratch.path(), name).await);
    }
    let waiting = origin.add(&engine, scratch.path(), "waiting").await;
    for _ in 0..4 {
        for _ in 0..3 {
            assert_ne!(origin.next().await.path, "/waiting");
        }
        for id in &started {
            wait_for_state(&engine, id, DownloadState::Downloading).await;
        }
        engine.set_conditions(conditions(false)).unwrap();
        for id in &started {
            wait_for_state(&engine, id, DownloadState::Queued).await;
        }
        let order: Vec<_> = engine.list().into_iter().map(|item| item.id).collect();
        assert_eq!(order[..3], started);
        assert_eq!(order[3], waiting);
        engine.set_conditions(conditions(true)).unwrap();
    }
}

#[tokio::test]
async fn a_full_queue_respects_manual_stops_when_the_connection_flaps_and_the_app_restarts() {
    const SLOTS: usize = 20;
    let mut origin = Origin::start().await;
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");
    let engine = Engine::open(state.clone()).unwrap();
    engine.set_max_active(SLOTS).unwrap();
    engine
        .set_transfer_policy(TransferPolicy {
            wifi_only: true,
            ..Default::default()
        })
        .unwrap();
    let mut ids = vec![];
    for n in 0..SLOTS + 4 {
        ids.push(origin.add(&engine, scratch.path(), &n.to_string()).await);
    }
    let connected = Conditions {
        online: Some(true),
        wifi: Some(true),
        ..Default::default()
    };
    let disconnected = Conditions {
        online: Some(false),
        wifi: Some(false),
        ..Default::default()
    };
    engine.set_conditions(connected).unwrap();
    let mut pending = vec![];
    for _ in 0..SLOTS {
        pending.push(origin.next().await);
    }
    for id in &ids[..SLOTS] {
        wait_for_state(&engine, id, DownloadState::Downloading).await;
    }
    // Reconnect before the first cancellation has drained, then go offline again.
    engine.set_conditions(disconnected).unwrap();
    engine.set_conditions(connected).unwrap();
    engine.set_conditions(disconnected).unwrap();
    let (groups, remainder) = ids.as_chunks::<3>();
    assert!(remainder.is_empty());
    for [paused, canceled, _] in groups {
        engine.pause(paused).unwrap();
        engine.cancel(canceled).unwrap();
    }
    drop(pending);
    timeout(Duration::from_secs(5), async {
        while engine.has_running_transfers() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    origin.assert_quiet().await;
    drop(engine);

    let engine = Engine::open(state).unwrap();
    engine.start_queued().unwrap();
    origin.assert_quiet().await;
    engine.set_conditions(connected).unwrap();
    let mut expected: std::collections::HashSet<_> =
        (2..ids.len()).step_by(3).map(|n| format!("/{n}")).collect();
    while !expected.is_empty() {
        let incoming = origin.next().await;
        assert!(
            expected.remove(&incoming.path),
            "unexpected request: {}",
            incoming.path
        );
        incoming.finish.send(()).unwrap();
    }
    for [paused, canceled, resumed] in groups {
        assert_eq!(
            engine.download(paused).unwrap().state,
            DownloadState::Paused
        );
        assert_eq!(
            engine.download(canceled).unwrap().state,
            DownloadState::Canceled
        );
        wait_for_state(&engine, resumed, DownloadState::Completed).await;
    }
    origin.assert_quiet().await;
}

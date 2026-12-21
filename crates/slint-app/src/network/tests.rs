use super::*;
use super::{
    submission::{sent, Draft},
    tracking::TrackingError,
};
use bododownload_engine::DownloadState;
use bododownload_lan::{HostConfig, RemoteDownload};
use slint::Model;

fn pending() -> RemoteDownload {
    RemoteDownload {
        id: uuid::Uuid::new_v4().to_string(),
        file_name: "queued.zip".into(),
        state: DownloadState::Queued,
        bytes_written: 0,
        total_bytes: Some(200),
        speed_bps: 0,
        connections: 0,
        error: None,
    }
}

async fn fixture(dir: &Path) -> (Network, Host, String) {
    receiver_fixture(dir, Engine::open(dir.join("receiver")).unwrap()).await
}

async fn receiver_fixture(dir: &Path, receiver: Engine) -> (Network, Host, String) {
    let host = Host::start(
        receiver,
        HostConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            destination: dir.to_owned(),
            state_directory: dir.join("host"),
            reserve_bytes: 0,
            device_name: "Receiver".into(),
        },
    )
    .await
    .unwrap();
    let saved = bododownload_lan::pair(host.invite(false).unwrap(), "Sender".into())
        .await
        .unwrap();
    let id = saved.peer_id.clone();
    let network = Network {
        registry: Arc::new(devices::DeviceRegistry::new(dir.join("registry"))),
        receiver: Mutex::new(None),
        engine: Engine::open(dir.join("sender")).unwrap(),
        downloads: dir.to_owned(),
        jobs: Mutex::new(vec![]),
        unresolved: Mutex::new(None),
        ui: Default::default(),
    };
    network.registry.remember(saved).unwrap();
    (network, host, id)
}

#[tokio::test]
async fn receiver_probes_once_for_the_name_and_replays_the_same_submission() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let receiver = Engine::open_organized(root.join("receiver"), &root, false, None).unwrap();
    receiver.set_queue_held(true).unwrap();
    let (network, host, target) = receiver_fixture(&root, receiver.clone()).await;
    let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut draft = Draft {
        link: format!("http://{}/download?id=42", origin.local_addr().unwrap()),
        name: String::new(),
        target,
        key: "first".into(),
    };
    let requests = Arc::new(AtomicUsize::new(0));
    let counter = requests.clone();
    let server = tokio::spawn(async move {
        loop {
            let (mut socket, _) = origin.accept().await.unwrap();
            let mut headers = BufReader::new(&mut socket).lines();
            while headers
                .next_line()
                .await
                .unwrap()
                .is_some_and(|l| !l.is_empty())
            {}
            let n = counter.fetch_add(1, Ordering::SeqCst);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\
                 Content-Disposition: attachment; filename=server-{n}.zip\r\n\r\nabc"
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });

    receiver
        .set_transfer_policy(bododownload_engine::TransferPolicy {
            wifi_only: true,
            ..Default::default()
        })
        .unwrap();
    assert!(network.send(&draft).await.is_err());
    assert_eq!(requests.load(Ordering::SeqCst), 0);
    receiver.set_transfer_policy(Default::default()).unwrap();

    // Lose the sender's receipt after the receiver has already admitted the file.
    let receipts = network.registry.directory().join("sent.json");
    std::fs::create_dir(&receipts).unwrap();
    assert!(network.send(&draft).await.is_err());
    assert_eq!(receiver.list().len(), 1);
    std::fs::remove_dir(&receipts).unwrap();
    network.send(&draft).await.unwrap();
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    let files = receiver.list();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].file_name, "server-0.zip");
    assert_eq!(Path::new(&files[0].directory), root.join("Compressed"));
    assert!(network.unresolved.lock().await.is_none());

    draft.key = "second".into();
    draft.name = "chosen.pdf".into();
    network.send(&draft).await.unwrap();
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    assert!(receiver
        .list()
        .iter()
        .any(|file| file.file_name == "chosen.pdf"
            && Path::new(&file.directory) == root.join("Documents")));
    server.abort();
    host.stop().await.unwrap();
}

#[tokio::test]
async fn deleted_downloads_and_revoked_pairs_stop_polling_without_claiming_completion() {
    i_slint_backend_testing::init_no_event_loop();
    let app = App::new().unwrap();
    let session = app.global::<Session>();
    let dir = tempfile::tempdir().unwrap();
    let (network, host, id) = fixture(dir.path()).await;
    for expected in ["No longer listed", "Access revoked"] {
        if expected == "Access revoked" {
            host.revoke(&id).unwrap();
        }
        network
            .track(&id, "Receiver".into(), pending())
            .await
            .unwrap();
        Request::Poll.run(&network).await.unwrap();
        show(&session, network.view().await.unwrap());
        assert!(!session.get_track_sent(), "{expected} should be terminal");
        let row = session.get_sent().row_data(0).unwrap();
        assert!(
            row.note.contains(expected),
            "unexpected state: {}",
            row.note
        );
        assert!(row.percent < 1.);
        let saved = std::fs::read(network.registry.directory().join("sent.json")).unwrap();
        let restored: Vec<Job> = serde_json::from_slice(&saved).unwrap();
        assert!(!restored.iter().any(Job::pending));
    }
    host.stop().await.unwrap();
}

#[tokio::test]
async fn late_send_response_cannot_restore_a_forgotten_device() {
    let dir = tempfile::tempdir().unwrap();
    let (network, host, id) = fixture(dir.path()).await;
    Request::Remove(id.clone()).run(&network).await.unwrap();
    let _ = network.track(&id, "Receiver".into(), pending()).await;
    assert!(network.jobs.lock().await.is_empty());
    host.stop().await.unwrap();
}

#[tokio::test]
async fn temporary_outage_keeps_jobs_pending_and_preserves_the_legacy_record_format() {
    let dir = tempfile::tempdir().unwrap();
    let (network, host, id) = fixture(dir.path()).await;
    network
        .track(&id, "Receiver".into(), pending())
        .await
        .unwrap();
    host.stop().await.unwrap();
    Request::Poll.run(&network).await.unwrap();
    let jobs = network.jobs.lock().await;
    assert!(jobs[0].pending());
    let serialized = serde_json::to_value(&jobs[0]).unwrap();
    assert!(serialized.get("tracking_error").is_none());
    assert!(serde_json::from_value::<Job>(serialized).unwrap().pending());
}

#[test]
fn a_successful_send_must_not_erase_the_next_link_edited_while_waiting() {
    i_slint_backend_testing::init_no_event_loop();
    let app = App::new().unwrap();
    let session = app.global::<Session>();
    session.on_new_id(|| "another".into());
    session.invoke_options();
    session.set_request_id("original".into());
    session.set_target("peer".into());
    session.set_link("https://example.test/one".into());
    let original = Draft::read(&session);
    session.set_link("https://example.test/two".into());
    sent(&session, &original);
    assert_eq!(session.get_link(), "https://example.test/two");
    assert_eq!(session.get_request_id(), "another");
    assert!(session.get_opened());
    let next = Draft::read(&session);
    sent(&session, &next);
    assert!(session.get_link().is_empty());
    assert!(!session.get_opened());
}

#[tokio::test]
async fn repeated_receipts_report_unsuccessful_handoffs_without_duplicating_rows() {
    let dir = tempfile::tempdir().unwrap();
    let (network, host, id) = fixture(dir.path()).await;
    let mut receipt = pending();
    network
        .track(&id, "Receiver".into(), receipt.clone())
        .await
        .unwrap();
    for (state, word) in [
        (DownloadState::Failed, "failed"),
        (DownloadState::Canceled, "canceled"),
    ] {
        receipt.state = state;
        let error = network
            .track(&id, "Receiver".into(), receipt.clone())
            .await
            .unwrap_err();
        assert!(error.to_string().contains(word));
        let jobs = network.jobs.lock().await;
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].last.state, state);
        assert!(!jobs[0].pending());
    }
    host.stop().await.unwrap();
}

#[tokio::test]
async fn renewal_recovers_revoked_tracking_and_rejects_stale_poll_errors() {
    let dir = tempfile::tempdir().unwrap();
    let (network, host, id) = fixture(dir.path()).await;
    let previous = network.registry.paired(&id).unwrap();
    let receipt = pending();
    network
        .track(&id, "Receiver".into(), pending())
        .await
        .unwrap();
    Request::Poll.run(&network).await.unwrap();
    network
        .track(&id, "Receiver".into(), receipt.clone())
        .await
        .unwrap();
    network
        .apply_poll(
            &id,
            &receipt.id,
            Some(&previous),
            Err(TrackingError::Revoked),
        )
        .await
        .unwrap();
    assert!(!network.jobs.lock().await[0].pending());
    let invite = host.invite(false).unwrap();
    network
        .pair(
            &format!(
                "BODO1 {} {} {}",
                invite.address, invite.token, invite.certificate
            ),
            false,
        )
        .await
        .unwrap();
    let renewed = network.registry.paired(&id).unwrap();
    assert!(previous.token != renewed.token);
    let mut moved = renewed.clone();
    moved.address.set_ip(std::net::Ipv4Addr::new(127, 0, 0, 2));
    assert!(!current_reply(&renewed, &moved, false));
    assert!(current_reply(&renewed, &moved, true));
    // A 401 from the previous connection arrives after renewal completes.
    network
        .apply_poll(
            &id,
            &receipt.id,
            Some(&previous),
            Err(TrackingError::Revoked),
        )
        .await
        .unwrap();
    assert!(network.jobs.lock().await[0].pending());
    let saved = std::fs::read(network.registry.directory().join("sent.json")).unwrap();
    let restored: Vec<Job> = serde_json::from_slice(&saved).unwrap();
    assert!(restored[0].pending());
    assert!(matches!(
        restored[1].tracking_error,
        Some(TrackingError::Removed)
    ));
    host.stop().await.unwrap();
}

#[tokio::test]
async fn status_updates_settings_and_handoff_targets_but_never_restores_a_forgotten_peer() {
    i_slint_backend_testing::init_no_event_loop();
    let app = App::new().unwrap();
    let session = app.global::<Session>();
    let dir = tempfile::tempdir().unwrap();
    let (network, host, id) = fixture(dir.path()).await;
    show(&session, network.view().await.unwrap());
    let address = "127.0.0.1:47631".parse().unwrap();
    for (available, problem) in [("2 GB", ""), ("", "Not reachable now")] {
        view::apply_status(&session, &id, address, available, problem);
        let peer = session.get_peers().row_data(0).unwrap();
        let target = session.get_targets().row_data(0).unwrap();
        assert_eq!(peer, target);
        assert_eq!(target.address, "127.0.0.1:47631");
        assert_eq!(target.available, available);
        assert_eq!(target.problem, problem);
    }
    Request::Remove(id.clone()).run(&network).await.unwrap();
    show(&session, network.view().await.unwrap());
    view::apply_status(&session, &id, address, "2 GB", "");
    assert_eq!(session.get_peers().row_count(), 0);
    assert_eq!(session.get_targets().row_count(), 0);
    host.stop().await.unwrap();
}

#[tokio::test]
async fn an_unrelated_poll_reply_cannot_replace_the_tracked_download() {
    let dir = tempfile::tempdir().unwrap();
    let (network, host, id) = fixture(dir.path()).await;
    let peer = network.registry.paired(&id).unwrap();
    let receipt = pending();
    network
        .track(&id, "Receiver".into(), receipt.clone())
        .await
        .unwrap();
    let mut unrelated = pending();
    unrelated.state = DownloadState::Completed;
    network
        .apply_poll(&id, &receipt.id, Some(&peer), Ok(unrelated))
        .await
        .unwrap();
    {
        let jobs = network.jobs.lock().await;
        assert_eq!(jobs[0].last.id, receipt.id);
        assert!(jobs[0].pending());
    }
    host.stop().await.unwrap();
}

use super::*;
use bododownload_engine::DownloadState;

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
    let host = Host::start(
        Engine::open(dir.join("receiver")).unwrap(),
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
        ui: Default::default(),
    };
    network.registry.remember(saved).unwrap();
    (network, host, id)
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
        network.action("poll", "", false, false).await.unwrap();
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
    network.action("remove", &id, false, false).await.unwrap();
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
    network.action("poll", "", false, false).await.unwrap();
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
    network.action("poll", "", false, false).await.unwrap();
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

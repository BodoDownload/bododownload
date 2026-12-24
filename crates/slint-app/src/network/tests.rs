use super::*;
use super::{
    receiver::needs_rebind,
    submission::{sent, Draft},
    tracking::TrackingError,
};
use crate::{PanelId, Setting};
use bododownload_engine::{AddRequest, DownloadState};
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

/// Tests never listen on the real network, so there is no address by default.
fn unpaired(dir: &Path) -> Network {
    Network {
        registry: Arc::new(devices::DeviceRegistry::new(dir.join("registry"))),
        receiver: Mutex::new(None),
        address: |_| None,
        engine: Engine::open(dir.join("sender")).unwrap(),
        downloads: dir.to_owned(),
        jobs: Mutex::new(vec![]),
        unresolved: Mutex::new(None),
        stop_sending: tokio::sync::watch::Sender::new(Stop::None),
        ui: Default::default(),
    }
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
    let network = unpaired(dir);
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

#[tokio::test]
async fn an_edited_retry_is_a_new_request_and_the_original_still_replays() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let dir = tempfile::tempdir().unwrap();
    let receiver = Engine::open(dir.path().join("receiver")).unwrap();
    receiver.set_queue_held(true).unwrap();
    let (network, host, target) = receiver_fixture(dir.path(), receiver.clone()).await;
    let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut draft = Draft {
        link: format!("http://{}/file", origin.local_addr().unwrap()),
        name: "first.zip".into(),
        target,
        key: "form".into(),
    };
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
            let response = "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc";
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    let names = || {
        let mut names: Vec<_> = receiver.list().into_iter().map(|d| d.file_name).collect();
        names.sort();
        names
    };
    // The receiver admits the first draft, but its receipt is lost here.
    let receipts = network.registry.directory().join("sent.json");
    std::fs::create_dir(&receipts).unwrap();
    assert!(network.send(&draft).await.is_err());
    std::fs::remove_dir(&receipts).unwrap();
    assert_eq!(names(), ["first.zip"]);

    draft.name = "second.zip".into();
    network.send(&draft).await.unwrap();
    assert_eq!(names(), ["first.zip", "second.zip"]);
    draft.name = "first.zip".into();
    network.send(&draft).await.unwrap();
    assert_eq!(names(), ["first.zip", "second.zip"]);
    assert_eq!(network.jobs.lock().await.len(), 2);
    server.abort();
    host.stop().await.unwrap();
}

#[tokio::test]
async fn a_missing_receiving_folder_is_explained_and_can_be_replaced() {
    i_slint_backend_testing::init_no_event_loop();
    let app = App::new().unwrap();
    let session = app.global::<Session>();
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("unplugged");
    let mut network = unpaired(dir.path());
    save(
        &network.registry.directory().join("receive.json"),
        &serde_json::json!({"enabled": true, "destination": missing}),
    )
    .unwrap();
    // Having a network does not help until the folder is back.
    network.address = |_| Some(Ipv4Addr::LOCALHOST);
    for request in [Request::Start, Request::Receiving(true), Request::Invite] {
        let error = request.run(&network).await.unwrap_err().to_string();
        assert!(error.contains("unplugged"), "{error}");
        assert!(error.contains("Choose another folder."), "{error}");
    }
    show(&session, network.view().await.unwrap());
    assert!(session.get_receiving(), "the saved choice is still on");
    assert!(session.get_receive_problem().contains("folder"));
    assert_eq!(session.get_receive_folder(), missing.to_str().unwrap());

    // Choosing a folder works before the next network is there.
    network.address = |_| None;
    let valid = dir.path().join("valid");
    std::fs::create_dir(&valid).unwrap();
    Request::Folder(valid.clone()).run(&network).await.unwrap();
    show(&session, network.view().await.unwrap());
    assert!(session.get_receiving());
    assert_eq!(session.get_receive_folder(), valid.to_str().unwrap());
    assert!(session.get_receive_problem().contains("local network"));

    // Opening the app offline is not an error, and receiving can be turned off there.
    Request::Start.run(&network).await.unwrap();
    Request::Receiving(false).run(&network).await.unwrap();
    show(&session, network.view().await.unwrap());
    assert!(!session.get_receiving());
    assert!(session.get_receive_problem().is_empty());
    Request::Folder(dir.path().to_owned())
        .run(&network)
        .await
        .unwrap();
    let config = network.config().unwrap();
    assert!(!config.enabled, "a new folder must not turn receiving on");
    assert_eq!(network.destination(&config), dir.path());
    assert!(network.receiver.lock().await.is_none());
}

#[test]
fn a_receiver_restarts_when_its_address_or_its_socket_is_gone() {
    let ip = Some(Ipv4Addr::new(192, 168, 1, 20));
    assert!(!needs_rebind(ip, ip, true));
    assert!(needs_rebind(ip, ip, false));
    assert!(needs_rebind(None, ip, true));
    assert!(needs_rebind(ip, None, true));
    assert!(!needs_rebind(None, None, true));
}

#[tokio::test]
async fn a_failed_row_follows_a_retry_on_the_other_device() {
    let dir = tempfile::tempdir().unwrap();
    let receiver = Engine::open(dir.path().join("receiver")).unwrap();
    receiver.set_queue_held(true).unwrap();
    let (network, host, id) = receiver_fixture(dir.path(), receiver.clone()).await;
    let retried = receiver
        .add_remote(
            AddRequest {
                url: "http://127.0.0.1:9/file.zip".into(),
                directory: dir.path().to_str().unwrap().into(),
                file_name: Some("file.zip".into()),
                connections: None,
            },
            3,
            0,
            &id,
            "request",
        )
        .await
        .unwrap();
    let mut failed = RemoteDownload::from(retried);
    failed.state = DownloadState::Failed;
    let _ = network.track(&id, "Receiver".into(), failed.clone()).await;
    assert!(!network.jobs.lock().await[0].pending());
    let view = network.view().await.unwrap();
    assert_eq!(Request::Start.devices_to_check(&view), [id.as_str()]);

    assert!(network.refresh_failed(&id).await.unwrap());
    assert!(network.jobs.lock().await[0].pending());
    let saved = std::fs::read(network.registry.directory().join("sent.json")).unwrap();
    let restored: Vec<Job> = serde_json::from_slice(&saved).unwrap();
    assert!(restored[0].pending());
    let view = network.view().await.unwrap();
    assert!(Request::Start.devices_to_check(&view).is_empty());
    assert!(!network.refresh_failed(&id).await.unwrap());

    // A device that does not answer says nothing about the row.
    let _ = network.track(&id, "Receiver".into(), failed).await;
    host.stop().await.unwrap();
    assert!(!network.refresh_failed(&id).await.unwrap());
    assert!(network.jobs.lock().await[0].failed_on(&id));
}

#[tokio::test]
async fn a_code_pairs_back_a_known_device_without_granting_copies() {
    // This phone can already send to the computer. Now the computer enters its code.
    let dir = tempfile::tempdir().unwrap();
    let (phone, host, id) = fixture(dir.path()).await;
    let phone_host = Host::start(
        Engine::open(dir.path().join("phone")).unwrap(),
        HostConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            destination: dir.path().to_owned(),
            state_directory: dir.path().join("phone-host"),
            reserve_bytes: 0,
            device_name: "Phone".into(),
        },
    )
    .await
    .unwrap();
    *phone.receiver.lock().await = Some(phone_host);
    let code = phone.invite().await.unwrap();
    let other = tempfile::tempdir().unwrap();
    let computer = unpaired(other.path());
    *computer.receiver.lock().await = Some(host);
    computer.pair(&code, true).await.unwrap();

    let phones = computer.receiver.lock().await;
    let phones = phones.as_ref().unwrap().peers().unwrap();
    assert_eq!(phones.len(), 1, "the phone must not be listed twice");
    assert_eq!(phones[0].peer_id, id);
    assert_eq!(
        computer.registry.list().unwrap()[0].local.as_ref(),
        Some(&id)
    );
    let computers = phone.registry.list().unwrap();
    assert_eq!(computers.len(), 1);
    assert_eq!(computers[0].id, id);
    phone.connected(&id).await.unwrap();
    let granted = phone.receiver.lock().await;
    let granted = granted.as_ref().unwrap().peers().unwrap();
    assert_eq!(granted.len(), 1);
    assert!(!granted[0].allow_copy);
}

#[tokio::test]
async fn the_camera_link_pairs_like_the_pasted_code() {
    let dir = tempfile::tempdir().unwrap();
    let (computer, host, _) = fixture(dir.path()).await;
    *computer.receiver.lock().await = Some(host);
    let code = computer.invite().await.unwrap();
    let link = pairing::link(&code, "Farhan’s Mac & more ~ 100%");
    let (address, fragment) = link.split_once('#').unwrap();
    assert_eq!(address, "https://bododownload.com/pair");
    assert!(
        fragment
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.~:@+%*".contains(c)),
        "a scanner could rewrite {fragment}"
    );
    pairing::qr(&link).unwrap();

    let other = tempfile::tempdir().unwrap();
    let phone = unpaired(other.path());
    // The website's button opens the same code with the app's own scheme.
    let paired_back = phone
        .pair(&format!("bododownload://pair#{fragment}"), false)
        .await
        .unwrap();
    assert!(!paired_back);
    assert_eq!(phone.registry.list().unwrap().len(), 1);
    assert!(
        phone.pair(&link, false).await.is_err(),
        "a code works only once"
    );
}

#[tokio::test]
async fn an_opened_link_asks_before_it_pairs() {
    i_slint_backend_testing::init_no_event_loop();
    let dir = tempfile::tempdir().unwrap();
    let (computer, host, _) = fixture(dir.path()).await;
    *computer.receiver.lock().await = Some(host);
    let link = pairing::link(&computer.invite().await.unwrap(), "Office\u{202e}\n Mac");

    let app = App::new().unwrap();
    let s = app.global::<Session>();
    let requests = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = requests.clone();
    s.on_network(move |action, value| seen.borrow_mut().push((action, value.to_string())));
    let notes = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let noted = notes.clone();
    s.on_act(move |action, text| noted.borrow_mut().push((action, text.to_string())));

    // It opens over whatever the person was doing, and never pairs both ways by itself.
    s.invoke_show(PanelId::PairDevice);
    s.set_both_ways(true);
    pairing::opened(&app, &link);
    assert_eq!(s.get_panel(), PanelId::ConnectDevice);
    assert!(s.get_opened() && !s.get_both_ways());
    assert_eq!(s.get_opened_name(), "Office Mac");
    assert_eq!(s.get_code(), link);
    assert!(requests.borrow().is_empty(), "it paired without asking");
    s.invoke_dismiss();
    assert!(!s.get_opened() && s.get_code().is_empty());

    // It waits for a request that is still running.
    s.set_network_busy(true);
    pairing::opened(&app, &link);
    assert!(!s.get_opened() && s.get_opened_code() == link);
    s.set_network_busy(false);
    s.invoke_open_code();
    assert!(s.get_opened() && s.get_opened_code().is_empty());
    s.invoke_dismiss();

    for bad in [
        "bododownload://pair",
        "https://bododownload.com/pair#BODO1~192.168.1.2:47631~token~",
        "https://example.com/pair#BODO1~192.168.1.2:47631~token~certificate~Mac",
        &link.replace("/pair#", "/about#"),
        &format!("{link}{}", "a".repeat(8192)),
    ] {
        notes.borrow_mut().clear();
        pairing::opened(&app, bad);
        assert!(!s.get_opened(), "{bad} opened the prompt");
        assert_eq!(notes.borrow()[0].0, crate::ActionId::Notify);
    }
}

#[test]
fn sending_a_partial_download_only_locks_that_download() {
    i_slint_backend_testing::init_no_event_loop();
    let app = App::new().unwrap();
    let session = app.global::<Session>();
    session.set_detail(crate::Transfer {
        id: "partial".into(),
        ..Default::default()
    });
    session.invoke_show(PanelId::Details);
    let request = Request::capture(&session, NetworkAction::Handoff, "peer".into()).unwrap();
    request.set_busy(&session, true);
    assert_eq!(session.get_sending(), "partial");
    assert!(!session.get_busy());
    assert!(!session.get_network_busy());
    assert!(
        Request::capture(&session, NetworkAction::Handoff, "peer".into()).is_none(),
        "only one download can be sent at a time"
    );
    session.invoke_dismiss();
    assert!(!session.get_opened(), "Details must close while sending");

    // Finishing must not close Details that were opened for something else.
    session.invoke_show(PanelId::Details);
    request.set_busy(&session, false);
    assert!(session.get_sending().is_empty());
    request.finish(&session, Ok(None));
    assert!(session.get_opened());
    session.set_setting(Setting::Handoff);
    request.finish(&session, Ok(None));
    assert!(!session.get_opened());
}

#[tokio::test]
async fn stopping_a_send_releases_the_paused_download() {
    stop_a_send(false).await;
}

#[tokio::test]
async fn removing_a_device_stops_the_send_to_it() {
    stop_a_send(true).await;
}

async fn stop_a_send(remove: bool) {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    const RANGE: usize = 4 * 1024 * 1024;
    async fn until(test: impl Fn() -> bool) {
        tokio::time::timeout(Duration::from_secs(12), async {
            while !test() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    let dir = tempfile::tempdir().unwrap();
    let (network, host, peer) = fixture(dir.path()).await;
    let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/partial.zip", origin.local_addr().unwrap());
    let silent = Arc::new(AtomicBool::new(false));
    let waiting = Arc::new(AtomicUsize::new(0));
    let (hold, held) = (silent.clone(), waiting.clone());
    // One range never arrives. Later no request gets an answer at all.
    let server = tokio::spawn(async move {
        loop {
            let (mut socket, _) = origin.accept().await.unwrap();
            let (hold, held) = (hold.clone(), held.clone());
            tokio::spawn(async move {
                let mut headers = BufReader::new(&mut socket).lines();
                let mut range = None;
                while let Ok(Some(line)) = headers.next_line().await {
                    if line.is_empty() {
                        break;
                    }
                    if let Some(value) = line.to_lowercase().strip_prefix("range: bytes=") {
                        let (start, end) = value.split_once('-').unwrap();
                        let end: usize = end.trim().parse().unwrap();
                        range = Some((start.parse::<usize>().unwrap(), end));
                    }
                }
                let (start, end) = range.unwrap();
                if hold.load(SeqCst) || start == RANGE {
                    held.fetch_add(1, SeqCst);
                    std::future::pending::<()>().await;
                }
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\n\
                     Content-Range: bytes {start}-{end}/{}\r\nETag: \"fixture\"\r\n\
                     Connection: close\r\n\r\n",
                    end + 1 - start,
                    3 * RANGE
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&vec![b'x'; end + 1 - start]).await;
            });
        }
    });
    let engine = network.engine.clone();
    let id = engine
        .add(AddRequest {
            url,
            directory: dir.path().to_str().unwrap().into(),
            file_name: None,
            connections: Some(3),
        })
        .await
        .unwrap()
        .id;
    let item = || engine.download(&id).unwrap();
    until(|| item().bytes_written == (2 * RANGE) as u64).await;
    engine.pause(&id).unwrap();
    until(|| item().state == DownloadState::Paused).await;
    until(|| engine.transfer_activity(&id).unwrap().can_handoff).await;

    // The receiver checks the link before it reads the saved data.
    silent.store(true, SeqCst);
    waiting.store(0, SeqCst);
    let request = Request::Handoff {
        peer: peer.clone(),
        download: id.clone(),
    };
    let stop = async {
        until(|| waiting.load(SeqCst) > 0).await;
        assert!(engine.resume(&id).is_err(), "the send reserves the file");
        if remove {
            network.remove_device(&peer).await.unwrap();
        } else {
            network.stop_sending.send_replace(Stop::Any);
        }
    };
    let (sent, ()) = tokio::join!(request.run(&network), stop);
    assert!(sent.unwrap_err().to_string().contains("stays paused"));
    assert!(network.jobs.lock().await.is_empty());
    assert_eq!(item().state, DownloadState::Paused);
    assert_eq!(item().bytes_written, (2 * RANGE) as u64);
    engine.resume(&id).unwrap();
    server.abort();
    host.stop().await.unwrap();
}

#[tokio::test]
async fn quit_asks_once_before_it_stops_a_send() {
    use std::{cell::Cell, cell::RefCell, rc::Rc};

    i_slint_backend_testing::init_no_event_loop();
    let app = App::new().unwrap();
    let session = app.global::<Session>();
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path().join("queue")).unwrap();
    crate::lifecycle::connect(&app, &engine, false);
    let stops = Rc::new(Cell::new(0));
    let count = stops.clone();
    session.on_stop_sending(move || count.set(count.get() + 1));
    let notices = Rc::new(RefCell::new(Vec::new()));
    let log = notices.clone();
    session.on_act(move |_, text| log.borrow_mut().push(text.to_string()));
    session.on_finish_removal(|| true);
    session.set_sending("partial".into());
    assert!(!session.invoke_request_quit());
    assert_eq!(stops.get(), 0);
    assert!(notices.borrow()[0].contains("Quit again"));
    session.invoke_request_quit();
    assert_eq!(stops.get(), 1);
}

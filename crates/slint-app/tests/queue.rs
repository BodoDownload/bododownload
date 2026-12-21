//! Exercise the Slint callbacks, persisted engine and transfer worker together.
use bododownload_slint::{
    create_app, ActionId, NetworkAction, PanelId, SelectionPhase, Session, Setting,
};
use slint::{ComponentHandle, Model, Timer, TimerMode};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const CONTENT: &[u8] = b"BodoDownload Slint local HTTP fixture\n";

#[test]
fn held_queue_to_ready_and_undo() {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/flow.txt", socket.local_addr().unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let quit = stop.clone();
    socket.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        while !quit.load(Ordering::Acquire) {
            let (mut stream, _) = match socket.accept() {
                Ok(pair) => pair,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(error) => panic!("{error}"),
            };
            // Accepted sockets can inherit O_NONBLOCK on Darwin.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut input = BufReader::new(&stream).lines();
            let Some(Ok(request)) = input.next() else {
                continue;
            };
            for line in input {
                if line.is_err() || line.unwrap().is_empty() {
                    break;
                }
            }
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                CONTENT.len()
            );
            if !request.starts_with("HEAD ") {
                let _ = stream.write_all(CONTENT);
            }
        }
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    i_slint_backend_testing::init_integration_test_with_system_time();
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("downloads");
    let remote_dir = root.path().join("remote");
    std::fs::create_dir_all(&remote_dir).unwrap();
    let remote = bododownload_engine::Engine::open(root.path().join("second-queue")).unwrap();
    let host = runtime
        .block_on(bododownload_lan::Host::start(
            remote.clone(),
            bododownload_lan::HostConfig {
                bind: "127.0.0.1:0".parse().unwrap(),
                destination: remote_dir.clone(),
                device_name: "Second computer".into(),
                reserve_bytes: 1024 * 1024,
                state_directory: root.path().join("second-host"),
            },
        ))
        .unwrap();
    let invite = host.invite(false).unwrap();
    let code = format!(
        "BODO1 {} {} {}",
        invite.address, invite.token, invite.certificate
    );
    let app = create_app(root.path().join("state"), dir.clone()).unwrap();
    app.show().unwrap();
    let s = app.global::<Session>();
    s.invoke_show(PanelId::Settings);
    s.set_setting(Setting::Devices);
    s.invoke_show(PanelId::PairDevice);
    s.invoke_dismiss();
    assert_eq!(s.get_setting(), Setting::Devices);
    s.invoke_dismiss();
    assert!(s.get_opened());
    assert_eq!(s.get_panel(), PanelId::Settings);
    s.set_setting(Setting::Connections);
    s.set_setting_draft(6.);
    s.invoke_dismiss();
    s.set_setting(Setting::Connections);
    s.set_setting_draft(9.);
    s.invoke_dismiss();
    let prefs_path = root.path().join("state/flow-preferences.json");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let saved = std::fs::read(&prefs_path)
            .ok()
            .map(|data| serde_json::from_slice::<serde_json::Value>(&data).unwrap());
        if saved.is_some_and(|prefs| prefs["connections"] == 9) {
            break;
        }
        assert!(Instant::now() < deadline, "settings were not persisted");
        std::thread::sleep(Duration::from_millis(10));
    }
    s.set_setting(Setting::Downloads);
    s.invoke_choose_number(2.);
    s.set_setting(Setting::Speed);
    s.set_setting_draft(2.5);
    s.invoke_dismiss();
    assert_eq!(s.get_speed_limit(), 2.5);
    s.invoke_dismiss();
    assert!(!s.get_opened());
    s.invoke_act(ActionId::Speed, "12,5".into());
    assert_eq!(s.get_limit(), 2);
    assert_eq!(s.get_speed_limit(), 12.5);
    s.invoke_act(ActionId::Hold, "".into());
    assert!(s.get_held());
    s.set_link(url.as_str().into());
    s.invoke_quick_add();

    let timeout = Instant::now() + Duration::from_secs(15);
    let timer = Timer::default();
    let weak = app.as_weak();
    let mut started = false;
    let mut stage = 0;
    timer.start(TimerMode::Repeated, Duration::from_millis(30), move || {
        let app = weak.unwrap();
        let s = app.global::<Session>();
        assert!(
            Instant::now() < timeout,
            "Queue timed out: {}",
            s.get_message()
        );
        if s.get_busy()
            || s.get_network_busy()
            || s.get_pending().iter().any(|p| p.error.is_empty())
        {
            return;
        }
        if stage == 1 {
            let target = s
                .get_targets()
                .row_data(0)
                .unwrap_or_else(|| panic!("Pair failed: {}", s.get_message()));
            assert_eq!(target.name, "Second computer");
            let device = s.get_peers().row_data(0).unwrap();
            assert!(device.problem.is_empty(), "{}", device.problem);
            if device.available.is_empty() {
                return;
            }
            s.invoke_options();
            s.set_target(target.id);
            s.set_link(url.as_str().into());
            s.invoke_submit();
            stage = 2;
            return;
        }
        if stage == 2 {
            assert_eq!(s.get_sent().row_count(), 1, "{}", s.get_message());
            if !remote_dir.join("flow.txt").exists() {
                return;
            }
            assert_eq!(std::fs::read(remote_dir.join("flow.txt")).unwrap(), CONTENT);
            assert_eq!(s.get_total(), 1);
            assert_eq!(remote.list().len(), 1);
            s.invoke_network(
                NetworkAction::Remove,
                s.get_targets().row_data(0).unwrap().id,
            );
            stage = 3;
            return;
        }
        if stage == 3 {
            assert_eq!(s.get_targets().row_count(), 0);
            slint::quit_event_loop().unwrap();
            return;
        }
        assert_eq!(s.get_total(), 1, "{}", s.get_message());
        let row = s.get_rows().row_data(0).unwrap();
        assert_eq!(row.extension, "TXT");
        if !started {
            assert_eq!(row.state, "Queued");
            s.invoke_act(ActionId::Details, row.id.clone());
            assert!(s.get_detail().can_set_connections);
            assert_eq!(s.get_detail_override(), 0);
            s.set_setting(Setting::DetailConnections);
            s.invoke_choose_number(4.);
            assert_eq!(s.get_connections(), 9);
            s.invoke_dismiss();
            s.invoke_act(ActionId::Details, row.id.clone());
            assert_eq!(s.get_detail_override(), 4);
            s.set_setting(Setting::DetailConnections);
            s.invoke_choose_number(0.);
            assert_eq!(s.get_detail_override(), 0);
            s.invoke_dismiss();
            s.invoke_select_box(SelectionPhase::Begin, 0., 0., false, "".into());
            s.invoke_select_box(
                SelectionPhase::Move,
                row.top,
                row.top + 5.,
                false,
                "".into(),
            );
            assert_eq!(s.get_chosen(), 1);
            s.invoke_select_box(SelectionPhase::Cancel, 0., 0., false, "".into());
            assert_eq!(s.get_chosen(), 0);
            s.invoke_select_box(SelectionPhase::Begin, 0., 0., true, row.id.clone());
            s.invoke_select_box(SelectionPhase::Move, 0., 0., true, row.id.clone());
            assert_eq!(s.get_chosen(), 1);
            s.invoke_select_box(SelectionPhase::End, 0., 0., true, "".into());
            s.invoke_act(ActionId::Clear, "".into());
            s.invoke_act(ActionId::Menu, row.id.clone());
            assert_eq!(s.get_commands().row_data(0).unwrap().key, ActionId::Pause);
            s.invoke_dismiss();
            s.invoke_act(ActionId::Pause, row.id.clone());
            assert_eq!(s.get_rows().row_data(0).unwrap().state, "Paused");
            s.invoke_act(ActionId::Resume, row.id.clone());
            assert_eq!(s.get_rows().row_data(0).unwrap().state, "Queued");
            s.invoke_act(ActionId::PauseAll, "".into());
            assert!(s.get_resumable());
            s.invoke_act(ActionId::ResumePaused, "".into());
            assert!(!s.get_resumable());
            assert_eq!(s.get_rows().row_data(0).unwrap().state, "Queued");
            started = true;
            s.invoke_act(ActionId::Hold, "".into());
            return;
        }
        assert_ne!(row.state, "Failed", "{}", row.error);
        if row.state != "Completed" {
            return;
        }
        assert!(!row.can_set_connections);
        assert_eq!(
            std::fs::read(dir.join("BodoDownload/Documents/flow.txt")).unwrap(),
            CONTENT
        );
        s.invoke_tab(true);
        assert_eq!(s.get_rows().row_count(), 1);
        s.invoke_act(ActionId::Kind, "Video".into());
        assert!(s.get_filtered());
        assert_eq!(s.get_rows().row_count(), 0);
        s.set_query("flow".into());
        s.invoke_act(ActionId::AllKinds, "".into());
        assert!(!s.get_filtered());
        assert_eq!(s.get_query(), "flow");
        assert_eq!(s.get_rows().row_count(), 1);
        s.set_query("not-present".into());
        s.invoke_act(ActionId::Filter, "".into());
        assert_eq!(s.get_rows().row_count(), 0);
        s.invoke_act(ActionId::ClearFilter, "".into());
        s.invoke_act(ActionId::Delete, row.id);
        s.invoke_act(ActionId::Confirm, "".into());
        assert!(s.get_undo());
        assert_eq!(s.get_message(), "Removed 1 download");
        assert_eq!(s.get_total(), 0);
        s.invoke_act(ActionId::Undo, "".into());
        assert_eq!(s.get_complete(), 1);
        assert_eq!(
            std::fs::read(dir.join("BodoDownload/Documents/flow.txt")).unwrap(),
            CONTENT
        );
        stage = 1;
        s.invoke_network(NetworkAction::Pair, code.as_str().into());
    });
    slint::run_event_loop().unwrap();
    timer.stop();
    runtime.block_on(host.stop()).unwrap();
    stop.store(true, Ordering::Release);
    server.join().unwrap();
}

//! Drive the shipping form and both pause entry points against a sequential response.
use bododownload_slint::{create_app, ActionId, PanelId, Session, TransferStatus};
use slint::{ComponentHandle, Model, Timer, TimerMode};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn sequential_pause_requires_consent_and_preserves_the_requested_digest() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let server = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let url = format!("http://{}/fixture.zip", server.local_addr().unwrap());
    let (release, waiting) = tokio::sync::watch::channel(false);
    runtime.spawn(async move {
        while let Ok((mut stream, _)) = server.accept().await {
            let mut waiting = waiting.clone();
            tokio::spawn(async move {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let Ok(byte) = stream.read_u8().await else {
                        return;
                    };
                    request.push(byte);
                }
                let probe = String::from_utf8_lossy(&request)
                    .to_lowercase()
                    .contains("\r\nrange:");
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 1048576\r\nConnection: close\r\n\r\n",
                    )
                    .await;
                if probe {
                    return;
                }
                let block = vec![b'X'; 512 * 1024];
                let _ = stream.write_all(&block).await;
                if !*waiting.borrow() {
                    let _ = waiting.changed().await;
                }
                let _ = stream.write_all(&block).await;
            });
        }
    });
    i_slint_backend_testing::init_integration_test_with_system_time();
    let root = tempfile::tempdir().unwrap();
    let app = create_app(root.path().join("state"), root.path().join("downloads")).unwrap();
    app.show().unwrap();
    let s = app.global::<Session>();
    s.set_link(url.into());
    s.invoke_options();
    s.set_filename("fixture.zip".into());
    s.set_checksum("15d414601da8558309434ed89fe9bf86cef3d99f864a26b225c04b49f3653a7a".into());
    s.invoke_submit();
    let weak = app.as_weak();
    let deadline = Instant::now() + Duration::from_secs(15);
    let timer = Timer::default();
    let mut stage = 0;
    timer.start(TimerMode::Repeated, Duration::from_millis(40), move || {
        let app = weak.unwrap();
        let s = app.global::<Session>();
        assert!(
            Instant::now() < deadline,
            "stage {stage}: {}",
            s.get_message()
        );
        if s.get_busy() {
            return;
        }
        s.invoke_act(ActionId::Refresh, "".into());
        let Some(row) = s.get_rows().row_data(0) else {
            return;
        };
        assert_ne!(row.status, TransferStatus::Failed, "{}", row.error);
        match (stage, row.status) {
            (0, TransferStatus::Downloading) if row.has_bytes => {
                // Undo cannot bring this progress back either. Say so before removing it.
                s.invoke_act(ActionId::Delete, row.id.clone());
                assert_eq!(s.get_panel(), PanelId::ConfirmRemoval);
                assert_eq!(s.get_undo_restarts(), 1);
                s.invoke_dismiss();
                s.invoke_act(ActionId::Pause, row.id.clone());
                assert_eq!(s.get_panel(), PanelId::ConfirmPause);
                assert_eq!(s.get_restart_count(), 1);
                s.invoke_dismiss();
                s.invoke_act(ActionId::ConfirmPause, "".into());
                assert_eq!(
                    s.get_rows().row_data(0).unwrap().status,
                    TransferStatus::Downloading
                );
                s.invoke_act(ActionId::PauseAll, "".into());
                assert!(s.get_opened());
                assert_eq!(s.get_panel(), PanelId::ConfirmPause);
                s.invoke_act(ActionId::ConfirmPause, "".into());
                stage = 1;
            }
            (1, TransferStatus::Paused) => {
                assert!(!row.has_bytes);
                s.invoke_act(ActionId::Delete, row.id.clone());
                assert_eq!(s.get_undo_restarts(), 0);
                s.invoke_dismiss();
                s.invoke_act(ActionId::Details, row.id.clone());
                assert!(!s.get_can_handoff());
                assert!(s.get_can_relocate());
                assert_eq!(s.get_integrity(), "Required");
                s.invoke_dismiss();
                s.invoke_act(ActionId::Resume, row.id);
                stage = 2;
            }
            (2, TransferStatus::Downloading) if row.has_bytes => {
                s.invoke_act(ActionId::Pause, row.id);
                assert!(s.get_opened());
                assert_eq!(s.get_panel(), PanelId::ConfirmPause);
                release.send(true).unwrap();
                stage = 3;
            }
            (3, TransferStatus::Completed) => {
                assert!(!s.get_opened(), "nothing is left to pause");
                s.invoke_act(ActionId::Details, row.id);
                assert_eq!(s.get_integrity(), "Verified");
                slint::quit_event_loop().unwrap();
            }
            _ => (),
        }
    });
    slint::run_event_loop().unwrap();
    timer.stop();
    assert_eq!(
        std::fs::read(
            root.path()
                .join("downloads/BodoDownload/Compressed/fixture.zip")
        )
        .unwrap(),
        vec![b'X'; 1048576]
    );
}

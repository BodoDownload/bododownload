//! A removal that fails keeps the app open. The other downloads go on as if nothing happened.
use bododownload_slint::{create_app, ActionId, Session, TransferStatus};
use slint::{ComponentHandle, Model, Timer, TimerMode};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn running(s: &Session) -> bool {
    s.invoke_act(ActionId::Refresh, "".into());
    s.get_rows()
        .iter()
        .any(|row| row.status == TransferStatus::Downloading && row.has_bytes)
}

#[test]
fn a_refused_quit_leaves_downloads_running() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let server = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let link = format!("http://{}/file.zip", server.local_addr().unwrap());
    runtime.spawn(async move {
        while let Ok((mut stream, _)) = server.accept().await {
            tokio::spawn(async move {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let Ok(byte) = stream.read_u8().await else {
                        return;
                    };
                    request.push(byte);
                }
                let head =
                    b"HTTP/1.1 200 OK\r\nContent-Length: 1048576\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(head).await;
                if !String::from_utf8_lossy(&request)
                    .to_lowercase()
                    .contains("\r\nrange:")
                {
                    // The rest never arrives, so the download stays active.
                    let _ = stream.write_all(&vec![b'X'; 512 * 1024]).await;
                    std::future::pending::<()>().await;
                }
            });
        }
    });
    i_slint_backend_testing::init_integration_test_with_system_time();
    let root = tempfile::tempdir().unwrap();
    let app = create_app(root.path().join("state"), root.path().join("downloads")).unwrap();
    app.show().unwrap();
    app.global::<Session>().set_link(link.into());
    app.global::<Session>().invoke_quick_add();
    let start = Instant::now();
    let timer = Timer::default();
    let weak = app.as_weak();
    let (mut asked, mut late) = (None::<Instant>, false);
    let kept = std::rc::Rc::new(std::cell::Cell::new(false));
    let open = kept.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(30), move || {
        let app = weak.unwrap();
        let s = app.global::<Session>();
        assert!(start.elapsed() < Duration::from_secs(12));
        let running = running(&s);
        match asked {
            None if running => {
                let weak = app.as_weak();
                s.on_finish_removal(move || {
                    weak.unwrap().global::<Session>().set_removal_failed(true);
                    true
                });
                assert!(s.invoke_request_quit());
                assert!(
                    s.invoke_request_quit(),
                    "the first request also answers this one"
                );
                asked = Some(Instant::now());
            }
            Some(at) if !late && at.elapsed() > Duration::from_secs(1) => {
                assert!(running, "the refused quit stopped another download");
                // This removal starts while the download stops, after the first look at removals.
                let weak = app.as_weak();
                s.on_finish_removal(move || {
                    let app = weak.unwrap();
                    let s = app.global::<Session>();
                    let stopped = !self::running(&s);
                    s.set_removal_failed(stopped);
                    true
                });
                assert!(s.invoke_request_quit());
                (asked, late) = (Some(Instant::now()), true);
            }
            Some(at) if late && !open.get() && at.elapsed() > Duration::from_secs(1) => {
                open.set(true);
                slint::quit_event_loop().unwrap();
            }
            _ => (),
        }
    });
    slint::run_event_loop().unwrap();
    assert!(kept.get(), "the app quit without the last removal");
}

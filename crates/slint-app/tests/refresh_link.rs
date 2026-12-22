//! Pause a live download and refresh its link at once, without waiting for the pause to finish.
use bododownload_slint::{create_app, ActionId, PanelId, Session, TransferStatus};
use slint::{ComponentHandle, Model, Timer, TimerMode};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const SIZE: usize = 8 * 1024 * 1024;
const PREFIX: usize = 256 * 1024;

fn contents() -> Vec<u8> {
    (0..SIZE).map(|offset| (offset % 251) as u8).collect()
}

/// The first link stalls after a short part of each range. The new one sends everything.
async fn serve(mut stream: tokio::net::TcpStream, renewed: Arc<Mutex<Vec<(usize, usize)>>>) {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        let Ok(byte) = stream.read_u8().await else {
            return;
        };
        request.push(byte);
    }
    let request = String::from_utf8(request).unwrap().to_lowercase();
    let range = request.split("\r\nrange: bytes=").nth(1).unwrap();
    let (start, end) = range.split("\r\n").next().unwrap().split_once('-').unwrap();
    let (start, end): (usize, usize) = (start.parse().unwrap(), end.parse().unwrap());
    let body = &contents()[start..=end];
    let head = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nETag: \"v1\"\r\n\
         Content-Range: bytes {start}-{end}/{SIZE}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    if request.contains("signature=new") {
        renewed.lock().unwrap().push((start, end + 1));
    } else if body.len() > PREFIX {
        let _ = stream.write_all(&body[..PREFIX]).await;
        let _ = stream.read_u8().await;
        return;
    }
    let _ = stream.write_all(body).await;
}

#[test]
fn a_link_can_be_refreshed_as_soon_as_pause_is_pressed() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let server = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let link = format!("http://{}/file.zip", server.local_addr().unwrap());
    let renewed = Arc::new(Mutex::new(Vec::new()));
    let ranges = renewed.clone();
    runtime.spawn(async move {
        while let Ok((stream, _)) = server.accept().await {
            tokio::spawn(serve(stream, ranges.clone()));
        }
    });
    i_slint_backend_testing::init_integration_test_with_system_time();
    let root = tempfile::tempdir().unwrap();
    let app = create_app(root.path().join("state"), root.path().join("downloads")).unwrap();
    app.show().unwrap();
    let s = app.global::<Session>();
    s.set_link(format!("{link}?signature=old").into());
    s.invoke_options();
    s.invoke_submit();
    let weak = app.as_weak();
    let deadline = Instant::now() + Duration::from_secs(20);
    let timer = Timer::default();
    let mut paused = false;
    let mut finished = false;
    timer.start(TimerMode::Repeated, Duration::from_millis(40), move || {
        // The timer can fire once more before the event loop quits.
        if finished {
            return;
        }
        let app = weak.unwrap();
        let s = app.global::<Session>();
        assert!(Instant::now() < deadline, "{}", s.get_message());
        if s.get_busy() {
            return;
        }
        s.invoke_act(ActionId::Refresh, "".into());
        let Some(row) = s.get_rows().row_data(0) else {
            return;
        };
        assert_ne!(row.status, TransferStatus::Failed, "{}", row.error);
        if !paused && row.status == TransferStatus::Downloading && row.has_bytes {
            paused = true;
            let id = row.id;
            s.invoke_act(ActionId::Pause, id.clone());
            s.invoke_act(ActionId::Menu, id.clone());
            let offered = |key| s.get_commands().iter().any(|command| command.key == key);
            assert!(offered(ActionId::Resume) && offered(ActionId::Fresh));
            s.invoke_dismiss();
            s.invoke_act(ActionId::Details, id.clone());
            assert!(s.get_can_refresh());
            s.invoke_act(ActionId::Fresh, id);
            assert_eq!(s.get_panel(), PanelId::FreshLink);
            s.set_replacement_link(format!("{link}?signature=new").into());
            s.invoke_submit();
            assert!(s.get_busy(), "{}", s.get_message());
        } else if paused {
            assert!(!s.get_opened(), "{}", s.get_message());
            if row.status == TransferStatus::Completed {
                s.invoke_act(ActionId::Details, row.id);
                assert!(!s.get_can_refresh());
                finished = true;
                slint::quit_event_loop().unwrap();
            }
        }
    });
    slint::run_event_loop().unwrap();
    timer.stop();
    let saved = root
        .path()
        .join("downloads/BodoDownload/Compressed/file.zip");
    assert!(std::fs::read(saved).unwrap() == contents());
    // The start of the file was already saved, so the new link never sends all of it.
    let sent: usize = renewed.lock().unwrap().iter().map(|(a, b)| b - a).sum();
    assert!(sent < SIZE, "{sent}");
}

//! Quit while links are still being read and removed downloads are still stopping.
use bododownload_engine::Engine;
use bododownload_slint::{create_app, ActionId, ReviewAction, Session, Setting, TransferStatus};
use slint::{ComponentHandle, Model, Timer, TimerMode};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn add(s: &Session, links: &[String]) {
    s.set_link(links.join("\n").into());
    s.invoke_quick_add();
    assert_eq!(s.get_setting(), Setting::Review);
    s.invoke_review(ReviewAction::Download, 0);
    assert_eq!(s.get_pending().row_count(), links.len());
}

#[test]
fn quit_keeps_new_links_and_finishes_removals() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let server = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let origin = format!("http://{}", server.local_addr().unwrap());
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
                let request = String::from_utf8_lossy(&request).to_lowercase();
                if !request.contains("/slow-") {
                    let _ = stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 1048576\r\nConnection: close\r\n\r\n",
                        )
                        .await;
                    if request.contains("\r\nrange:") {
                        return;
                    }
                    let block = vec![b'X'; 512 * 1024];
                    let _ = stream.write_all(&block).await;
                }
                // No answer is ever complete. The slow links do not even get a header.
                std::future::pending::<()>().await;
            });
        }
    });
    i_slint_backend_testing::init_integration_test_with_system_time();
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let downloads = root.path().join("downloads");
    let app = create_app(state.clone(), downloads.clone()).unwrap();
    app.show().unwrap();
    let running = ["first", "second"].map(|name| format!("{origin}/{name}.zip"));
    add(&app.global::<Session>(), &running);
    let slow = [1, 2, 3, 4, 5, 6].map(|i| format!("{origin}/slow-{i}.zip"));
    let links = slow.clone();
    let start = Instant::now();
    let timer = Timer::default();
    let weak = app.as_weak();
    let mut quitting = false;
    timer.start(TimerMode::Repeated, Duration::from_millis(30), move || {
        let app = weak.unwrap();
        let s = app.global::<Session>();
        assert!(
            start.elapsed() < Duration::from_secs(12),
            "quitting {quitting}: {}",
            s.get_message()
        );
        if quitting {
            return;
        }
        s.invoke_act(ActionId::Refresh, "".into());
        let ids: Vec<_> = s
            .get_rows()
            .iter()
            .filter(|row| row.status == TransferStatus::Downloading && row.has_bytes)
            .map(|row| row.id)
            .collect();
        if ids.len() < 2 || s.get_pending().row_count() > 0 {
            return;
        }
        quitting = true;
        // The first download can still be stopping when the second one is removed.
        for id in ids {
            s.invoke_act(ActionId::Delete, id);
            s.invoke_act(ActionId::Confirm, "".into());
            assert_eq!(s.get_message(), "Removed 1 download");
        }
        assert_eq!(s.get_total(), 0);
        add(&s, &links);
        assert!(s.invoke_request_quit());
    });
    slint::run_event_loop().unwrap();
    timer.stop();
    app.hide().unwrap();
    drop(app);
    drop(_guard);
    drop(runtime);
    let queue =
        Engine::open_organized(state, &downloads.join("BodoDownload"), false, None).unwrap();
    let mut saved: Vec<_> = queue.list().into_iter().map(|d| d.url).collect();
    saved.sort();
    assert_eq!(saved, slow);
}

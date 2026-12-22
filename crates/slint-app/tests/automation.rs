//! Deterministic integration through the actual input and review callbacks.
//! Policy is closed throughout this test. No probes or transfers can reach a server.
use bododownload_slint::{create_app, ActionId, PanelId, Session, Setting};
use slint::{ComponentHandle, Model, Timer, TimerMode};
use std::time::{Duration, Instant};

#[test]
fn paste_review_duplicate_choice_and_persisted_automation() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    i_slint_backend_testing::init_integration_test_with_system_time();
    let tmp = tempfile::tempdir().unwrap();
    let downloads = tmp.path().join("Downloads");
    let state = tmp.path().join("state");
    let app = create_app(state.clone(), downloads.clone()).unwrap();
    let s = app.global::<Session>();
    app.show().unwrap();
    // Exercise the focused input using the test backend's private clipboard.
    // Slint maps Command to Control on macOS.
    use slint::platform::{Key, WindowEvent};
    let paste = "https://example.invalid/paste.pdf?token=one";
    app.invoke_copy_link(paste.into());
    s.set_link("old draft".into());
    let window = app.window();
    window.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    for key in ["l", "a", "v"] {
        window.dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        window.dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    }
    window.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
    assert_eq!(s.get_link(), paste);
    s.set_link("".into());
    s.set_shared_link("https://example.invalid/a.pdf https://example.invalid/b.pdf".into());
    s.invoke_open_shared();
    assert_eq!(s.get_setting(), Setting::Review);
    assert!(!s.get_opened());
    assert_eq!(s.get_chosen_links(), 2);
    s.invoke_dismiss();
    assert_eq!(s.get_pending().row_count(), 0);
    s.invoke_schedule("22:00".into(), "07:00".into(), true, false);
    let timer = Timer::default();
    let start = Instant::now();
    let mut stage = 0;
    let weak = app.as_weak();
    let first = "https://example.invalid/1.pdf";
    timer.start(TimerMode::Repeated, Duration::from_millis(30), move || {
        let app = weak.unwrap();
        let s = app.global::<Session>();
        assert!(
            start.elapsed() < Duration::from_secs(12),
            "stage {stage} failed: {}",
            s.get_message()
        );
        match stage {
            0 if !s.get_waiting().is_empty() => {
                // The sheet previews the same folder the engine assigns. A
                // manual name wins, and a new form resets an exact folder.
                s.set_link("https://example.invalid/manual%2EPDF?file=fake.exe".into());
                s.invoke_options();
                assert_eq!(s.get_suggested_category(), "Documents");
                s.set_checksum("xyz".into());
                s.invoke_submit();
                assert!(s.get_message().contains("64 hexadecimal"));
                assert!(!s.get_busy());
                assert_eq!(s.get_total(), 0);
                s.set_filename("setup.MSI".into());
                assert_eq!(s.get_suggested_category(), "Programs");
                s.set_exact_folder(true);
                assert_eq!(s.get_suggested_category(), "");
                s.invoke_dismiss();
                s.invoke_options();
                assert_eq!(s.get_checksum(), "");
                assert_eq!(s.get_suggested_category(), "Documents");
                s.invoke_dismiss();
                s.set_link(
                    (1..=20)
                        .map(|i| {
                            let ext = match i % 3 {
                                0 => "zip",
                                1 => "pdf",
                                _ => "mp3",
                            };
                            format!("https://example.invalid/{i}.{ext}\n")
                        })
                        .collect::<String>()
                        .into(),
                );
                s.invoke_quick_add();
                assert_eq!(s.get_setting(), Setting::Review);
                assert_eq!(s.get_chosen_links(), 20);
                assert_eq!(s.get_total(), 0);
                s.invoke_review(bododownload_slint::ReviewAction::Toggle, 19);
                assert_eq!(s.get_chosen_links(), 19);
                s.invoke_review(bododownload_slint::ReviewAction::Download, 0);
                stage = 1;
            }
            1 if s.get_pending().row_count() == 0 && s.get_total() == 19 => {
                assert!(s.get_rows().iter().all(|row| row.state == "Queued"));
                s.set_link(format!("{first}#fragment").into());
                s.invoke_quick_add();
                assert_eq!(s.get_setting(), Setting::Duplicate);
                s.invoke_review(bododownload_slint::ReviewAction::Existing, 0);
                assert_eq!(s.get_panel(), PanelId::Details);
                assert_eq!(s.get_batch_count(), 19);
                s.invoke_act(ActionId::SelectBatch, s.get_detail().id);
                assert_eq!(s.get_chosen(), 19);
                s.invoke_tab(false);
                s.set_link(format!("{first}\nhttps://example.invalid/new.pdf").into());
                s.invoke_options();
                s.invoke_submit();
                assert_eq!(s.get_setting(), Setting::Review);
                assert_eq!(s.get_chosen_links(), 1);
                s.invoke_dismiss();
                s.set_link(first.into());
                s.invoke_submit();
                assert_eq!(s.get_setting(), Setting::Duplicate);
                s.invoke_review(bododownload_slint::ReviewAction::Again, 0);
                stage = 2;
            }
            2 if !s.get_busy() && s.get_total() == 20 => {
                // A list can reduce to one URL. Never feed the original list to a
                // single-URL parser, which silently joins lines in a query string.
                let url = "https://example.invalid/quick.pdf?token=one";
                s.set_link(format!("{url}\n{url}").into());
                s.invoke_quick_add();
                assert_eq!(s.get_pending().row_data(0).unwrap().url, url);
                stage = 3;
            }
            3 if s.get_pending().row_count() == 0 && s.get_total() == 21 => {
                s.invoke_options();
                let url = "https://example.invalid/form.pdf";
                s.set_link(format!("{url} {url}#same").into());
                s.invoke_submit();
                assert!(s.get_busy(), "{}", s.get_message());
                stage = 4;
            }
            4 if !s.get_busy() && s.get_total() == 22 => {
                let draft = "https://example.invalid/next.pdf";
                let id = s.get_rows().row_data(0).unwrap().id;
                s.invoke_act(ActionId::Pause, id.clone());
                s.set_link(draft.into());
                s.invoke_act(ActionId::Fresh, id.clone());
                s.set_replacement_link("https://example.invalid/cancel.pdf".into());
                s.invoke_dismiss();
                assert_eq!(s.get_link(), draft);
                s.invoke_act(ActionId::Fresh, id);
                assert!(s.get_replacement_link().is_empty());
                s.set_replacement_link("https://example.invalid/replaced.pdf".into());
                s.invoke_submit();
                stage = 5;
            }
            5 if !s.get_busy() && !s.get_opened() => {
                // Quit is queued. A repeated tick while the removal is being
                // committed must not delete a second download.
                stage = 6;
                assert_eq!(s.get_total(), 22);
                assert_eq!(s.get_link(), "https://example.invalid/next.pdf");
                let renewed = s.get_detail().id;
                let id = s.get_rows().iter().find(|d| d.id != renewed).unwrap().id;
                s.invoke_act(ActionId::Delete, id);
                s.invoke_act(ActionId::Confirm, "".into());
                assert!(s.get_undo());
                assert_eq!(s.get_total(), 21);
                s.set_busy(true);
                assert!(!s.invoke_request_quit());
                s.set_busy(false);
                s.set_accepting(true);
                assert!(!s.invoke_request_quit());
                s.set_accepting(false);
                assert!(s.invoke_request_quit());
            }
            _ => {}
        }
    });
    slint::run_event_loop().unwrap();
    timer.stop();
    app.hide().unwrap();
    drop(s); // Slint globals own their callbacks independently of the window handle.
    drop(app);
    drop(_guard);
    drop(runtime);
    let queue = bododownload_engine::Engine::open_organized(
        state,
        &downloads.join("BodoDownload"),
        false,
        None,
    )
    .unwrap();
    assert_eq!(queue.transfer_policy().start_minute, Some(1320));
    assert!(queue.transfer_policy().wifi_only);
    assert_eq!(queue.list().len(), 21, "quit resurrected a removed file");
    assert!(queue
        .existing("https://example.invalid/replaced.pdf")
        .is_some());
    let base = downloads.join("BodoDownload").canonicalize().unwrap();
    for item in queue.list() {
        let folder = match item.file_name.rsplit_once('.').unwrap().1 {
            "pdf" => "Documents",
            "zip" => "Compressed",
            "mp3" => "Music",
            ext => panic!("unexpected extension {ext}"),
        };
        assert_eq!(std::path::Path::new(&item.directory), base.join(folder));
    }
}

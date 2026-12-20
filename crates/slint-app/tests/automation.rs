//! Deterministic integration through the actual input and review callbacks.
//! Policy is closed throughout this test. No probes or transfers can reach a server.
use bododownload_slint::{create_app, Session, Setting};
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
    s.set_shared_link("https://example.invalid/a.pdf https://example.invalid/b.pdf".into());
    s.invoke_open_shared();
    assert_eq!(s.get_setting(), Setting::Review);
    assert!(!s.get_opened());
    assert_eq!(s.get_chosen_links(), 2);
    s.invoke_dismiss();
    assert_eq!(s.get_pending().row_count(), 0);
    s.invoke_schedule("22:00".into(), "07:00".into(), true, false);
    s.invoke_save_rule(1, "PDF".into(), "Reading".into(), -1);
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
            "stage {stage} failed: {} {}",
            s.get_message(),
            s.get_rule_error()
        );
        match stage {
            0 if s.get_rules().row_count() == 1 && !s.get_waiting().is_empty() => {
                s.set_link(
                    (1..=20)
                        .map(|i| format!("https://example.invalid/{i}.pdf\n"))
                        .collect::<String>()
                        .into(),
                );
                s.invoke_quick_add();
                assert_eq!(s.get_setting(), Setting::Review);
                assert_eq!(s.get_chosen_links(), 20);
                assert_eq!(s.get_total(), 0);
                s.invoke_review("toggle".into(), 19);
                assert_eq!(s.get_chosen_links(), 19);
                s.invoke_review("download".into(), 0);
                stage = 1;
            }
            1 if s.get_pending().row_count() == 0 && s.get_total() == 19 => {
                assert!(s.get_rows().iter().all(|row| row.state == "Queued"));
                s.set_link(format!("{first}#fragment").into());
                s.invoke_quick_add();
                assert_eq!(s.get_setting(), Setting::Duplicate);
                s.invoke_review("existing".into(), 0);
                assert_eq!(s.get_panel(), "Details");
                assert_eq!(s.get_batch_count(), 19);
                s.invoke_act("select-batch".into(), s.get_detail().id);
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
                s.invoke_review("again".into(), 0);
                stage = 2;
            }
            2 if !s.get_busy() && s.get_total() == 20 => {
                slint::quit_event_loop().unwrap();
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
    assert_eq!(queue.folder_rules().len(), 1);
    assert!(queue
        .list()
        .iter()
        .all(|d| std::path::Path::new(&d.directory).ends_with("Reading")));
}

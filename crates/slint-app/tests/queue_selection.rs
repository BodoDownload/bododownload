//! Exercise selection through the installed app's callbacks and a held queue.
//! No worker can open a network connection while this fixture is running.
use bododownload_engine::{AddRequest, DownloadErrorCode, DownloadState, Engine};
use bododownload_slint::{
    create_app, ActionId, PanelId, ReviewAction, SelectionPhase, Session, Setting, TransferGroup,
    TransferStatus,
};
use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
use serde_json::Value;
use slint::{
    platform::{Key, WindowEvent},
    ComponentHandle, LogicalSize, Model,
};
use std::{fs, path::Path};

fn seed(runtime: &tokio::runtime::Runtime, state: &Path, files: &Path) {
    fs::create_dir_all(files).unwrap();
    let engine = Engine::open(state.to_owned()).unwrap();
    engine.set_queue_held(true).unwrap();
    for name in ["paused", "retry", "expired", "undo"] {
        let row = runtime
            .block_on(engine.add(AddRequest {
                url: format!("https://example.invalid/{name}.zip"),
                directory: files.to_string_lossy().into_owned(),
                file_name: Some(format!("{name}.zip")),
                connections: Some(1),
            }))
            .unwrap();
        engine.pause(&row.id).unwrap();
    }
    drop(engine);

    // Use real records and IDs, replacing only the outcome of two transfers.
    let path = state.join("queue.json");
    let mut queue: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for record in queue["downloads"].as_array_mut().unwrap() {
        let d = &mut record["download"];
        if matches!(d["fileName"].as_str(), Some("retry.zip" | "expired.zip")) {
            d["state"] = serde_json::to_value(DownloadState::Failed).unwrap();
            if d["fileName"] == "expired.zip" {
                d["errorCode"] =
                    serde_json::to_value(DownloadErrorCode::LinkRefreshRequired).unwrap();
            }
        }
    }
    fs::write(path, serde_json::to_vec(&queue).unwrap()).unwrap();
}

#[test]
fn shortcuts_and_toolbar_recheck_the_live_queue_and_respect_undo() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        renderer_name: Some("software".into()),
        mock_time: true,
        threading: true,
        ..Default::default()
    })))
    .unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let files = tmp.path().join("files");
    seed(&runtime, &state, &files);
    let app = create_app(state, files).unwrap();
    app.window().set_size(LogicalSize::new(1100., 840.));
    app.show().unwrap();
    let s = app.global::<Session>();
    assert!(s.get_held());
    let find = |name: &str| {
        s.get_rows()
            .iter()
            .find(|r| format!("{}{}", r.title, r.tail) == name)
            .unwrap()
    };
    let undo = find("undo.zip");
    let paused = find("paused.zip");
    let retry = find("retry.zip");
    let expired = find("expired.zip");
    assert_eq!(expired.primary, ActionId::Fresh);
    assert_eq!(retry.primary, ActionId::Retry);
    s.invoke_act(ActionId::Delete, undo.id.clone());
    s.invoke_act(ActionId::Confirm, "".into());
    assert_eq!(s.get_total(), 3);
    assert!(s.get_undo());

    // A pending removal stays outside Select all and does not prevent Deselect all.
    assert_eq!(s.get_selection_action(), ActionId::SelectAll);
    s.invoke_act(s.get_selection_action(), "".into());
    assert_eq!(s.get_chosen(), 3);
    assert_eq!(s.get_selection_action(), ActionId::Clear);
    s.invoke_act(s.get_selection_action(), "".into());
    assert_eq!(s.get_chosen(), 0);

    // A stale row command and Resume all must both skip pending removal.
    s.invoke_act(ActionId::Resume, undo.id);
    s.invoke_act(s.get_bulk_action(), "".into());
    assert_eq!(find("paused.zip").status, TransferStatus::Queued);
    assert_eq!(find("retry.zip").primary, ActionId::Retry);
    assert_eq!(find("expired.zip").primary, ActionId::Fresh);
    s.invoke_act(ActionId::Undo, "".into());
    assert_eq!(find("undo.zip").status, TransferStatus::Paused);

    // Pause all from the toolbar and native tray both use this command.
    assert_eq!(s.get_bulk_action(), ActionId::PauseAll);
    s.invoke_act(ActionId::PauseAll, "".into());
    s.invoke_select_group(TransferGroup::Failed);
    assert!(find("retry.zip").selected && find("expired.zip").selected);
    assert_eq!(s.get_chosen(), 2);
    s.invoke_act(ActionId::Toggle, paused.id.clone());
    assert_eq!(s.get_chosen(), 3);

    // A canceled drag rolls back to its initial selection once. Late or
    // duplicate cancellation must not erase an already committed selection.
    s.invoke_select_box(SelectionPhase::Begin, 0., 0., false, "".into());
    s.invoke_select_box(SelectionPhase::Move, -1., -1., false, "".into());
    assert_eq!(s.get_chosen(), 0);
    s.invoke_select_box(SelectionPhase::Cancel, 0., 0., false, "".into());
    assert_eq!(s.get_chosen(), 3);
    s.invoke_select_box(SelectionPhase::Cancel, 0., 0., false, "".into());
    assert_eq!(s.get_chosen(), 3, "duplicate cancel lost the selection");

    assert!(s.get_selected_resume() && !s.get_selected_pause());
    s.invoke_act(ActionId::Menu, paused.id.clone());
    let resume = s.get_commands().row_data(0).unwrap();
    assert_eq!(resume.key, ActionId::ResumeSelected);
    assert_eq!(resume.label, "Resume 2 downloads");
    s.invoke_dismiss();

    // Selecting with the mouse moves the shortcuts from the paste field to the list.
    for (text, pressed) in [
        (Key::Control.into(), true),
        ("l".into(), true),
        ("l".into(), false),
        (Key::Control.into(), false),
    ] {
        let text: slint::SharedString = text;
        app.window().dispatch_event(if pressed {
            WindowEvent::KeyPressed { text }
        } else {
            WindowEvent::KeyReleased { text }
        });
    }
    assert_eq!(s.get_chosen(), 0);
    s.invoke_select_group(TransferGroup::Failed);
    s.invoke_act(ActionId::Toggle, paused.id.clone());
    let space = || {
        app.window()
            .dispatch_event(WindowEvent::KeyPressed { text: " ".into() });
        app.window()
            .dispatch_event(WindowEvent::KeyReleased { text: " ".into() });
    };
    space();
    assert_eq!(s.get_chosen(), 0);
    assert_eq!(find("paused.zip").status, TransferStatus::Queued);
    assert_eq!(find("retry.zip").status, TransferStatus::Queued);
    assert_eq!(find("expired.zip").primary, ActionId::Fresh);
    assert_eq!(find("undo.zip").status, TransferStatus::Paused);

    // A menu action for a previous failure cannot resume a newly paused row.
    s.invoke_act(ActionId::Pause, retry.id.clone());
    s.invoke_act(ActionId::Retry, retry.id.clone());
    assert_eq!(find("retry.zip").status, TransferStatus::Paused);
    s.invoke_act(ActionId::Toggle, retry.id);
    s.invoke_act(ActionId::Toggle, paused.id);
    assert!(s.get_selected_resume() && s.get_selected_pause());
    space();
    assert_eq!(find("paused.zip").status, TransferStatus::Paused);
    assert_eq!(find("retry.zip").status, TransferStatus::Paused);

    #[cfg(debug_assertions)]
    check_selection_controls(&app);
    check_bulk_actions_and_removal(&runtime);
}

/// One row cannot resume because its remote file does not fit on the disk.
fn check_bulk_actions_and_removal(runtime: &tokio::runtime::Runtime) {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let files = tmp.path().join("files");
    fs::create_dir_all(&files).unwrap();
    let engine = Engine::open(state.clone()).unwrap();
    engine.set_queue_held(true).unwrap();
    for name in ["full.zip", "one.zip", "two.zip", "three.zip", "done.zip"] {
        let row = runtime
            .block_on(engine.add(AddRequest {
                url: format!("https://example.invalid/{name}"),
                directory: files.to_string_lossy().into_owned(),
                file_name: Some(name.into()),
                connections: Some(1),
            }))
            .unwrap();
        engine.pause(&row.id).unwrap();
    }
    drop(engine);
    let path = state.join("queue.json");
    let mut queue: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for record in queue["downloads"].as_array_mut().unwrap() {
        if record["download"]["fileName"] == "full.zip" {
            record["expected_length"] = (1u64 << 60).into();
            record["remote"] = serde_json::json!({
                "peer_id": "peer", "request_id": "request", "file_name": null, "reserve_bytes": 0
            });
        } else if record["download"]["fileName"] == "done.zip" {
            record["download"]["state"] = serde_json::to_value(DownloadState::Completed).unwrap();
        }
    }
    fs::write(path, serde_json::to_vec(&queue).unwrap()).unwrap();

    let app = create_app(state, files).unwrap();
    app.show().unwrap();
    let s = app.global::<Session>();
    let act = |cmd: ActionId, id: &str| s.invoke_act(cmd, id.into());
    let rows = || {
        let mut rows: Vec<_> = s.get_rows().iter().collect();
        rows.sort_by(|a, b| a.top.total_cmp(&b.top));
        rows
    };
    let get = |name: &str| rows().into_iter().find(|r| r.title == name);
    let id = |name: &str| get(name).unwrap().id;
    let status = |name: &str| get(name).unwrap().status;
    let queued = || {
        let names = rows()
            .into_iter()
            .filter(|r| r.status == TransferStatus::Queued)
            .map(|r| r.title.to_string());
        names.collect::<Vec<_>>()
    };

    // A removed row cannot anchor a range. The next click has to start a new one.
    act(ActionId::Toggle, &id("one.zip"));
    act(ActionId::Delete, &id("one.zip"));
    act(ActionId::Confirm, "");
    let visible = rows();
    assert_eq!(visible.len(), 4);
    act(ActionId::Range, &visible[0].id);
    act(ActionId::Range, &visible[3].id);
    assert_eq!(s.get_chosen(), 4);
    act(ActionId::Undo, "");

    // One failure neither stops the other downloads nor hides which one is left.
    act(ActionId::SelectAll, "");
    act(ActionId::ToggleBulk, "");
    assert!(s.get_message().contains("Not enough disk space"));
    assert_eq!(status("full.zip"), TransferStatus::Paused);
    for name in ["one.zip", "two.zip", "three.zip"] {
        assert_eq!(status(name), TransferStatus::Queued, "{name}");
    }
    assert_eq!(s.get_chosen(), 1);
    assert!(get("full.zip").unwrap().selected);

    // There is nothing to pause or resume here, so the selection stays.
    act(ActionId::Clear, "");
    act(ActionId::Toggle, &id("done.zip"));
    act(ActionId::ToggleBulk, "");
    assert_eq!(s.get_chosen(), 1);
    act(ActionId::Clear, "");

    // Undo returns queued downloads to their places.
    let order = queued();
    assert_eq!(order.len(), 3);
    act(ActionId::Delete, &id(&order[0]));
    act(ActionId::Confirm, "");
    assert_eq!(queued(), order[1..]);
    act(ActionId::Undo, "");
    assert_eq!(queued(), order);

    // Adding the link of a removed download again only brings back that one.
    act(ActionId::Toggle, &id(&order[0]));
    act(ActionId::Toggle, &id(&order[1]));
    act(ActionId::DeleteSelected, "");
    act(ActionId::Confirm, "");
    assert_eq!(s.get_message(), "Removed 2 downloads");
    s.set_link(format!("https://example.invalid/{}", order[1]).into());
    s.invoke_quick_add();
    assert_eq!(s.get_setting(), Setting::Duplicate);
    s.invoke_review(ReviewAction::Existing, 0);
    assert_eq!(queued(), order[1..]);
    assert!(s.get_undo());
    assert_eq!(s.get_message(), "Removed 1 download");
    act(ActionId::Undo, "");
    assert_eq!(queued(), order);

    // While one file moves to another folder, only that download is locked.
    act(ActionId::PauseAll, "");
    s.set_moving(id("two.zip"));
    act(ActionId::Refresh, "");
    let two = get("two.zip").unwrap();
    assert_eq!(two.feedback, "Moving…");
    assert_eq!(two.primary, ActionId::None);
    act(ActionId::Delete, &two.id);
    assert!(!s.get_opened());
    assert_eq!(s.get_message(), "Wait for the download to move first.");
    act(ActionId::SelectAll, "");
    act(ActionId::DeleteSelected, "");
    assert_eq!(s.get_panel(), PanelId::ConfirmRemoval);
    assert_eq!(s.get_deleting(), 4);
    s.invoke_dismiss();
    act(ActionId::ResumePaused, "");
    assert_eq!(status("one.zip"), TransferStatus::Queued);
    assert_eq!(status("three.zip"), TransferStatus::Queued);
    assert_eq!(status("two.zip"), TransferStatus::Paused);

    // The same is true while one is sent to another device.
    act(ActionId::PauseAll, "");
    s.set_moving("".into());
    s.set_sending(id("two.zip"));
    act(ActionId::Refresh, "");
    let two = get("two.zip").unwrap();
    assert_eq!(two.feedback, "Sending…");
    assert_eq!(two.primary, ActionId::None);
    act(ActionId::Delete, &two.id);
    assert!(!s.get_opened());
    assert_eq!(s.get_message(), "Stop sending this download first.");
    act(ActionId::SelectAll, "");
    act(ActionId::DeleteSelected, "");
    assert_eq!(s.get_deleting(), 4);
    s.invoke_dismiss();
    act(ActionId::ResumePaused, "");
    assert_eq!(status("one.zip"), TransferStatus::Queued);
    assert_eq!(status("two.zip"), TransferStatus::Paused);
}

#[cfg(debug_assertions)]
mod support;

#[cfg(debug_assertions)]
fn check_selection_controls(app: &bododownload_slint::App) {
    use bododownload_slint::Interaction;
    use i_slint_backend_testing::{mock_elapsed_time, ElementHandle};
    use slint::LogicalPosition;
    use std::time::Duration;

    let s = app.global::<Session>();
    let settle = || {
        app.window().take_snapshot().unwrap();
        mock_elapsed_time(Duration::from_millis(600));
        app.window().take_snapshot().unwrap();
    };
    let button = |label: &str, dock: bool| {
        ElementHandle::find_by_accessible_label(app, label)
            .find(|item| {
                item.computed_opacity() > 0. && (item.absolute_position().y > 420.) == dock
            })
            .unwrap_or_else(|| panic!("missing {label}, dock={dock}"))
    };
    let glyph =
        |button: &ElementHandle| support::glyph(&app.window().take_snapshot().unwrap(), button);
    for width in [1100., 320.] {
        app.window().set_size(LogicalSize::new(width, 840.));
        s.invoke_act(ActionId::Toggle, s.get_rows().row_data(0).unwrap().id);
        settle();
        assert_eq!(s.get_chosen(), 1);
        let select = button("Select all", true);
        let size = select.size();
        let select_icon = glyph(&select);
        select.invoke_accessible_default_action();
        settle();
        assert_eq!(s.get_chosen() as usize, s.get_rows().row_count());
        let deselect = button("Deselect all", true);
        assert_eq!(deselect.size(), size);
        assert!(
            select_icon != glyph(&deselect),
            "the dock kept the Select all icon"
        );
        if width == 1100. {
            let toolbar = button("Deselect all", false);
            let position = toolbar.absolute_position();
            let size = toolbar.size();
            app.window().dispatch_event(WindowEvent::PointerMoved {
                position: LogicalPosition::new(
                    position.x + size.width / 2.,
                    position.y + size.height / 2.,
                ),
            });
            settle();
            assert_eq!(app.global::<Interaction>().get_tooltip(), "Deselect all");
        }
        deselect.invoke_accessible_default_action();
        settle();
        assert_eq!(s.get_chosen(), 0);
        assert!(s.get_rows().iter().all(|row| !row.selected));
        assert_eq!(s.get_selection_action(), ActionId::SelectAll);
    }
}

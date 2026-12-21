//! Exercise selection through the installed app's callbacks and a held queue.
//! No worker can open a network connection while this fixture is running.
use bododownload_engine::{AddRequest, DownloadErrorCode, DownloadState, Engine};
use bododownload_slint::{
    create_app, ActionId, SelectionPhase, Session, TransferGroup, TransferStatus,
};
use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
use serde_json::Value;
use slint::{platform::WindowEvent, ComponentHandle, LogicalSize, Model};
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

    app.invoke_focus_queue();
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

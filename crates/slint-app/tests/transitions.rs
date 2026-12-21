//! Sample intermediate frames. A jump that corrects itself by the last frame
//! is invisible to tests that wait for the interface to settle.
#![cfg(debug_assertions)]

use bododownload_slint::{
    ActionId, App, Command, Interaction, PanelId, Section, Session, Transfer, TransferGroup,
    TransferStatus,
};
use i_slint_backend_testing::{
    mock_elapsed_time, ElementHandle, TestingBackend, TestingBackendOptions,
};
use slint::{ComponentHandle, LogicalSize, Model, VecModel};
use std::{rc::Rc, time::Duration};

#[test]
fn mobile_bars_and_queue_keep_their_layout_during_changes() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        renderer_name: Some("software".into()),
        mock_time: true,
        threading: true,
        ..Default::default()
    })))
    .unwrap();
    let app = App::new().unwrap();
    let s = app.global::<Session>();
    s.set_sample(true);
    s.set_mobile_storage(true);
    app.show().unwrap();
    app.window().set_size(LogicalSize::new(390., 844.));
    let frame = |ms| {
        mock_elapsed_time(Duration::from_millis(ms));
        app.window().take_snapshot().unwrap();
    };
    let settle = || {
        frame(0);
        frame(500);
    };
    let position = |label: &str| {
        ElementHandle::find_by_accessible_label(&app, label)
            .next()
            .unwrap_or_else(|| panic!("Missing {label}"))
            .absolute_position()
    };

    s.set_total(3);
    s.set_chosen(2);
    s.set_selected_pause(true);
    s.set_selected_resume(true);
    settle();
    let clear = position("Clear selection");
    s.set_chosen(0);
    s.set_selected_pause(false);
    s.set_selected_resume(false);
    frame(0);
    assert_eq!(position("Clear selection"), clear);
    frame(64);
    let leaving = position("Clear selection");
    assert_eq!(leaving.x, clear.x);
    assert!(leaving.y > clear.y);
    settle();

    // Confirming removal while an earlier message is up used to swap
    // the label in place, even for two consecutive identical removals.
    let remove = || s.invoke_announce("Removed 1 download".into(), true);
    app.global::<Interaction>().set_swapping(true);
    remove();
    frame(0);
    frame(48);
    let entering = position("Undo");
    app.global::<Interaction>().set_swapping(false);
    settle();
    let undo = position("Undo");
    assert!(entering.y > undo.y);
    s.invoke_clear_notice();
    remove();
    frame(0);
    frame(64);
    assert!(position("Undo").y > undo.y);
    frame(140);
    frame(48);
    assert!(position("Undo").y > undo.y);
    settle();
    assert_eq!(position("Undo"), undo);
    s.invoke_clear_notice();
    frame(0);
    assert_eq!(position("Undo"), undo);
    frame(64);
    let leaving = position("Undo");
    assert_eq!(leaving.x, undo.x);
    assert!(leaving.y > undo.y);
    settle();

    // The action sheet must look identical with or without a pending Undo.
    // Sample the actual action's location, independent of the screen size.
    remove();
    settle();
    s.set_commands(
        [Command {
            key: ActionId::Copy,
            target: "sample".into(),
            label: "Copy link".into(),
            ..Default::default()
        }]
        .into(),
    );
    s.invoke_show(PanelId::Actions);
    settle();
    let actions = || {
        let pixels = app.window().take_snapshot().unwrap();
        let start = position("Copy link").y as usize * pixels.width() as usize;
        pixels.as_slice()[start..].to_vec()
    };
    let with_undo = actions();
    s.invoke_clear_notice();
    settle();
    assert!(
        with_undo == actions(),
        "Undo covered the next file's actions"
    );
    s.invoke_dismiss();
    settle();

    // Starting the first transfer expands the limit picker above the list.
    // Its height must be counted once, even as the row changes groups.
    let group = |name: &str| {
        s.set_groups(
            [Section {
                name: name.into(),
                group: if name == "Paused" {
                    TransferGroup::Paused
                } else {
                    TransferGroup::Active
                },
                count: 1,
                ..Default::default()
            }]
            .as_slice()
            .into(),
        )
    };
    let transfer = |state: &str, top| Transfer {
        id: "test".into(),
        title: "sample".into(),
        tail: ".mp4".into(),
        group: if state == "Paused" {
            TransferGroup::Paused
        } else {
            TransferGroup::Active
        },
        state: state.into(),
        status: if state == "Paused" {
            TransferStatus::Paused
        } else {
            TransferStatus::Downloading
        },
        primary: if state == "Paused" {
            ActionId::Resume
        } else {
            ActionId::Pause
        },
        phone_top: top,
        ..Default::default()
    };
    s.set_total(1);
    s.set_limit(3);
    s.set_phone_height(104.);
    let rows = Rc::new(VecModel::from(vec![transfer("Paused", 38.)]));
    s.set_rows(rows.clone().into());
    group("Paused");
    settle();
    let mut last_y = position("sample.mp4, Paused").y;
    s.set_active(1);
    s.set_phone_height(112.);
    group("Downloading");
    rows.set_row_data(0, transfer("Downloading", 46.));
    for dt in [0, 48, 48, 48, 48, 48, 48, 200] {
        frame(dt);
        let header = position("Select Downloading").y;
        let row = position("sample.mp4, Downloading").y;
        assert!(header >= s.get_row_origin(), "limit picker overlaps header");
        assert!(row > header && row >= last_y);
        last_y = row;
    }
}

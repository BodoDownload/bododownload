//! Desktop context menus must leave the opening pointer outside every action.
#![cfg(debug_assertions)]
use bododownload_slint::{
    commands, ActionId, App, Flow, PanelId, Peer, Session, Setting, Transfer, TransferGroup,
    TransferStatus,
};
use i_slint_backend_testing::{
    mock_elapsed_time, ElementHandle, TestingBackend, TestingBackendOptions,
};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, LogicalSize, Model};
use std::{cell::RefCell, rc::Rc, time::Duration};

fn check_menu(app: &App, pointer: LogicalPosition, viewport: LogicalSize) -> LogicalPosition {
    let s = app.global::<Session>();
    assert!(s.get_opened() && s.get_panel() == PanelId::Actions);
    let menu = ElementHandle::find_by_element_id(app, "Commands::menu")
        .next()
        .expect("visible popover");
    let origin = menu.absolute_position();
    let size = menu.size();
    let right = origin.x + size.width;
    let bottom = origin.y + size.height;
    assert!(
        origin.x >= 0. && origin.y >= 0. && right <= viewport.width && bottom <= viewport.height,
        "menu {origin:?} {size:?} outside {viewport:?}"
    );
    assert!(
        right <= pointer.x - 6. || origin.x >= pointer.x + 6.,
        "menu {origin:?} {size:?} too close to {pointer:?}"
    );
    let mut delete = None;
    for command in s.get_commands().iter() {
        // Scope the lookup to the menu. Ready and the selection bar have
        // their own Show in folder and Clear selection buttons behind it.
        let button = menu
            .query_descendants()
            .match_accessible_label(command.label.as_str())
            .find_first()
            .unwrap_or_else(|| panic!("missing {}", command.label));
        let p = button.absolute_position();
        let b = button.size();
        assert!(b.width > 0. && b.height > 0. && button.computed_opacity() > 0.);
        assert!(
            p.x >= origin.x
                && p.x + b.width <= right
                && p.y >= origin.y
                && p.y + b.height <= bottom,
            "{} outside the menu at {pointer:?}",
            command.label
        );
        if matches!(command.key, ActionId::Delete | ActionId::DeleteSelected) {
            delete = Some(LogicalPosition::new(
                p.x + b.width / 2.,
                p.y + b.height / 2.,
            ));
        }
    }
    delete.expect("delete action")
}

/// The testing backend belongs to the process, so these checks share one test.
#[test]
fn menus_and_the_layers_they_open() {
    backend();
    right_click_keeps_delete_away_from_pointer_even_when_menu_flips();
    keys_follow_the_topmost_layer();
    a_long_press_menu_opens_at_the_finger_on_tablets();
}

fn right_click_keeps_delete_away_from_pointer_even_when_menu_flips() {
    let app = App::new().unwrap();
    let s = app.global::<Session>();
    s.set_sample(true);
    s.set_complete(2);
    s.set_list_height(160.);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let log = actions.clone();
    let weak = app.as_weak();
    s.on_act(move |key, id| {
        if key == ActionId::Menu {
            let app = weak.unwrap();
            let s = app.global::<Session>();
            let rows: Vec<_> = s.get_rows().iter().collect();
            let item = rows.iter().find(|row| row.id == id).unwrap();
            s.set_commands(
                commands::actions(
                    item,
                    &rows,
                    app.global::<Flow>().get_phone(),
                    s.get_mobile_storage(),
                    true,
                )
                .as_slice()
                .into(),
            );
            s.set_detail(item.clone());
            s.invoke_show(PanelId::Actions);
        } else {
            log.borrow_mut().push((key, id.to_string()));
        }
    });
    app.show().unwrap();
    let settle = || {
        app.window().take_snapshot().unwrap();
        mock_elapsed_time(Duration::from_millis(500));
        app.window().take_snapshot().unwrap();
    };
    let click = |position, button| {
        app.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        app.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        app.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        settle();
    };
    let press = |key: Key| {
        app.window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        app.window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    };
    for bulk in [false, true] {
        let rows = ["Guide", "Map"].map(|name| Transfer {
            id: name.into(),
            title: name.into(),
            tail: ".pdf".into(),
            state: "Completed".into(),
            status: TransferStatus::Completed,
            primary: ActionId::Open,
            group: TransferGroup::Recent,
            selected: bulk,
            top: if name == "Guide" { 0. } else { 80. },
            ..Default::default()
        });
        s.set_rows(rows.as_slice().into());
        s.set_chosen(if bulk { 2 } else { 0 });
        let desktop = LogicalSize::new(1100., 780.);
        app.window().set_size(desktop);
        for ready in [false, true] {
            s.set_ready(ready);
            settle();
            settle();
            let pointer = LogicalPosition::new(s.get_row_left() + 125., s.get_row_origin() + 31.);
            click(pointer, PointerEventButton::Right);
            let delete = check_menu(&app, pointer, desktop);
            assert!(actions.borrow().is_empty());
            // A deliberate click requests the existing confirmation.
            click(delete, PointerEventButton::Left);
            let (delete, target) = if bulk {
                (ActionId::DeleteSelected, "")
            } else {
                (ActionId::Delete, "Guide")
            };
            assert_eq!(actions.take(), [(delete, target.to_owned())]);
            assert!(!s.get_opened());
        }
        // The shortcut should request the same confirmation as a click, even
        // if the first (non-destructive) command has keyboard focus.
        for key in [Key::Delete, Key::Backspace] {
            s.invoke_menu("Map".into(), 400., 300., 0.);
            settle();
            app.window()
                .dispatch_event(WindowEvent::KeyPressRepeated { text: key.into() });
            app.window().dispatch_event(WindowEvent::KeyPressed {
                text: Key::Shift.into(),
            });
            press(key);
            app.window().dispatch_event(WindowEvent::KeyReleased {
                text: Key::Shift.into(),
            });
            s.set_release_required(true);
            s.set_release_version("1.0.0".into());
            press(key);
            assert!(s.get_release_modal());
            press(Key::Escape);
            assert!(s.get_release_modal());
            s.set_release_required(false);
            s.set_release_version("".into());
            settle();
            assert!(actions.borrow().is_empty() && s.get_opened());
            press(key);
            let (delete, target) = if bulk {
                (ActionId::DeleteSelected, "")
            } else {
                (ActionId::Delete, "Map")
            };
            assert_eq!(actions.take(), [(delete, target.to_owned())]);
            assert!(!s.get_opened());
            settle();
        }
        // The same popover also opens from More. Keep the whole button clear
        // even in a wide window that can fit a menu on its right.
        for x in [300., 980.] {
            let y = desktop.height - 12.;
            s.invoke_menu("Guide".into(), x, y, 44.);
            settle();
            for px in [x, x + 44.] {
                check_menu(&app, LogicalPosition::new(px, y - 22.), desktop);
            }
            s.invoke_dismiss();
            settle();
        }
        // At the shortest desktop height, a centered menu may fit neither
        // above nor below the pointer. Its actions must stay inside the window.
        let small = LogicalSize::new(840., 320.);
        app.window().set_size(small);
        settle();
        for (x, y) in [(1., 1.), (1., 319.), (420., 160.), (839., 1.), (839., 319.)] {
            s.invoke_menu("Guide".into(), x, y, 0.);
            settle();
            check_menu(&app, LogicalPosition::new(x, y), small);
            s.invoke_dismiss();
            settle();
            assert!(actions.borrow().is_empty());
        }
    }

    app.window().set_size(LogicalSize::new(390., 780.));
    settle();
    s.invoke_menu("Guide".into(), 150., 300., 0.);
    settle();
    press(Key::Delete);
    press(Key::Backspace);
    assert!(actions.borrow().is_empty() && s.get_opened());
    press(Key::Escape);
    assert!(!s.get_opened() && actions.borrow().is_empty());
    settle();

    // The phone menu targets one file even when both files are selected.
    // Expanding the window must not broaden the keyboard shortcut's scope.
    assert_eq!(s.get_chosen(), 2);
    s.invoke_menu("Guide".into(), 150., 300., 0.);
    settle();
    app.window().set_size(LogicalSize::new(1100., 780.));
    settle();
    press(Key::Delete);
    assert_eq!(actions.take(), [(ActionId::Delete, "Guide".to_owned())]);
    settle();

    // Check an actual row after scrolling at 150% desktop display scaling.
    let desktop = LogicalSize::new(1000., 720.);
    app.window()
        .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.5 });
    // TestingWindow assumes 1x in set_size. Size its backing buffer in
    // physical pixels, then deliver the corresponding logical resize.
    app.window()
        .set_size(desktop.to_physical(app.window().scale_factor()));
    app.window()
        .dispatch_event(WindowEvent::Resized { size: desktop });
    s.set_chosen(0);
    s.set_ready(true);
    let rows: Vec<_> = (0..30)
        .map(|i| Transfer {
            id: format!("item-{i}").into(),
            title: format!("Document {i}").into(),
            tail: ".pdf".into(),
            state: "Completed".into(),
            status: TransferStatus::Completed,
            primary: ActionId::Open,
            group: TransferGroup::Recent,
            top: i as f32 * 64.,
            ..Default::default()
        })
        .collect();
    s.set_rows(rows.as_slice().into());
    s.set_complete(30);
    s.set_list_height(30. * 64.);
    settle();
    settle();
    app.window().dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(500., 520.),
        delta_x: 0.,
        delta_y: -800.,
    });
    settle();
    settle();
    assert!(s.get_row_origin() < 0.);
    let pointer = LogicalPosition::new(800., 650.);
    click(pointer, PointerEventButton::Right);
    assert!((s.get_menu_x() - pointer.x).abs() < 1.);
    assert!((s.get_menu_y() - pointer.y).abs() < 1.);
    check_menu(&app, pointer, desktop);
    assert!(actions.borrow().is_empty());
}

fn backend() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        renderer_name: Some("software".into()),
        mock_time: true,
        threading: true,
        ..Default::default()
    })))
    .unwrap();
}

fn settle(app: &App) {
    for _ in 0..2 {
        app.window().take_snapshot().unwrap();
        mock_elapsed_time(Duration::from_millis(500));
    }
    app.window().take_snapshot().unwrap();
}

/// A closing menu, sheet or prompt must hand the keyboard to the layer below it.
fn keys_follow_the_topmost_layer() {
    let app = App::new().unwrap();
    let s = app.global::<Session>();
    s.set_sample(true);
    let log = Rc::new(RefCell::new(Vec::new()));
    let calls = log.clone();
    let weak = app.as_weak();
    s.on_act(move |key, value| {
        let app = weak.unwrap();
        let s = app.global::<Session>();
        match key {
            ActionId::Menu => {
                let item = s.get_rows().row_data(0).unwrap();
                let actions = commands::actions(&item, &[item.clone()], false, false, true);
                s.set_commands(actions.as_slice().into());
                s.set_detail(item);
                s.invoke_show(PanelId::Actions);
            }
            ActionId::Details => s.invoke_show(PanelId::Details),
            _ => calls.borrow_mut().push(format!("{key:?} {value}")),
        }
    });
    let calls = log.clone();
    s.on_submit(move || calls.borrow_mut().push("submit".into()));
    let calls = log.clone();
    s.on_pending_action(move |_, _| calls.borrow_mut().push("quick add".into()));
    let calls = log.clone();
    s.on_accept_release(move || calls.borrow_mut().push("update".into()));
    app.window().set_size(LogicalSize::new(1100., 780.));
    app.show().unwrap();
    settle(&app);
    let send = |text: slint::SharedString, pressed: bool| {
        app.window().dispatch_event(if pressed {
            WindowEvent::KeyPressed { text }
        } else {
            WindowEvent::KeyReleased { text }
        });
    };
    let press = |key: &str| {
        send(key.into(), true);
        send(key.into(), false);
        settle(&app);
    };
    let control = |key: &str| {
        send(Key::Control.into(), true);
        press(key);
        send(Key::Control.into(), false);
    };
    let escape = String::from(char::from(Key::Escape));
    let enter = String::from(char::from(Key::Return));
    let tab = String::from(char::from(Key::Tab));
    let link = "https://example.invalid/a.zip";

    // The menu closes and Details opens in one step.
    let row = Transfer {
        id: "Guide".into(),
        title: "Guide".into(),
        tail: ".pdf".into(),
        status: TransferStatus::Paused,
        primary: ActionId::Resume,
        ..Default::default()
    };
    s.set_rows([row].as_slice().into());
    s.invoke_menu("Guide".into(), 300., 300., 0.);
    settle(&app);
    ElementHandle::find_by_accessible_label(&app, "Details")
        .next()
        .expect("Details in the menu")
        .invoke_accessible_default_action();
    settle(&app);
    assert!(s.get_opened() && s.get_panel() == PanelId::Details);
    press(&escape);
    assert!(!s.get_opened(), "Escape did not reach Details");

    // Return belongs to the form in front, not to the paste field behind it.
    control("l");
    s.set_link(link.into());
    s.invoke_options();
    settle(&app);
    log.borrow_mut().clear();
    press(&enter);
    assert_eq!(log.take(), ["submit"]);
    s.invoke_quick_add();
    assert!(log.take().is_empty());
    press(&escape);
    assert!(!s.get_opened());
    s.set_link("".into());
    control("n");
    press("x");
    assert_eq!(s.get_link(), "x", "an empty form starts in its link field");
    ElementHandle::find_by_accessible_label(&app, "Download URL")
        .next()
        .expect("the field is named by its title");
    // A sheet that no row opened gives the focus back to the form.
    s.set_setting(Setting::Duplicate);
    settle(&app);
    press(&escape);
    assert!(s.get_opened() && s.get_setting() == Setting::None);
    press("y");
    assert!(s.get_link().contains('y'), "{}", s.get_link());
    press(&escape);
    assert!(!s.get_opened());

    // The same sheet can open without a form.
    s.set_setting(Setting::Duplicate);
    settle(&app);
    press(&escape);
    assert_eq!(s.get_setting(), Setting::None);
    control("n");
    assert!(s.get_opened(), "the shortcuts stopped after a sheet");
    press(&escape);

    // The row that opened a sheet can disappear before the sheet closes.
    let mut detail = s.get_rows().row_data(0).unwrap();
    detail.can_set_connections = true;
    s.set_detail(detail.clone());
    s.invoke_show(PanelId::Details);
    settle(&app);
    let open_row = |label: &str| {
        ElementHandle::find_by_accessible_label(&app, label)
            .next()
            .unwrap_or_else(|| panic!("{label} is missing"))
            .invoke_accessible_default_action();
        settle(&app);
        assert!(s.get_setting() != Setting::None, "{label}");
    };
    open_row("Connections");
    detail.can_set_connections = false;
    s.set_detail(detail);
    settle(&app);
    press(&escape);
    assert!(s.get_opened() && s.get_setting() == Setting::None);
    press(&escape);
    assert!(!s.get_opened(), "Details did not get the focus back");

    // A sent download closes its sheet and Details together.
    s.set_can_handoff(true);
    s.set_targets([Peer::default()].as_slice().into());
    s.invoke_show(PanelId::Details);
    settle(&app);
    open_row("Continue on…");
    s.invoke_cancel_setting();
    s.invoke_dismiss();
    settle(&app);
    control("n");
    assert!(s.get_opened(), "the closing row kept the focus");
    press(&escape);

    // Pair a device returns to the sheet it was opened from.
    s.invoke_show(PanelId::PairDevice);
    settle(&app);
    s.invoke_dismiss();
    settle(&app);
    assert_eq!(s.get_setting(), Setting::Devices);
    press(&escape);
    assert_eq!(s.get_setting(), Setting::None);
    press(&escape);
    assert!(!s.get_opened());

    // The tray can replace the panel while one of its sheets is open.
    s.invoke_show(PanelId::Settings);
    settle(&app);
    open_row("Connections per file");
    s.invoke_show(PanelId::ConfirmPause);
    settle(&app);
    press(&escape);
    assert!(!s.get_opened(), "the new panel did not get the focus");

    // On a phone the row that opened a sheet can hide when the last download ends.
    app.window().set_size(LogicalSize::new(400., 780.));
    s.set_active(1);
    settle(&app);
    open_row("Downloads at once");
    s.set_active(0);
    settle(&app);
    press(&escape);
    assert_eq!(s.get_setting(), Setting::None);
    control("n");
    assert!(s.get_opened(), "the hidden row took the focus");
    press(&escape);
    app.window().set_size(LogicalSize::new(1100., 780.));
    settle(&app);

    // A sheet that opens behind the update prompt leaves the keys to the prompt.
    s.invoke_show(PanelId::PairDevice);
    settle(&app);
    s.set_release_action("Restart now".into());
    s.set_release_version("9.0.0".into());
    s.set_release_required(true);
    settle(&app);
    s.invoke_dismiss();
    settle(&app);
    log.borrow_mut().clear();
    press(&enter);
    assert_eq!(log.take(), ["update"]);
    assert_eq!(s.get_setting(), Setting::Devices);
    s.set_release_required(false);
    settle(&app);
    press(&escape);
    press(&escape);
    assert!(!s.get_opened() && s.get_setting() == Setting::None);

    // A required update takes every key, and its button works without a mouse.
    control("l");
    s.set_link("".into());
    s.set_release_action("Restart now".into());
    s.set_release_version("9.0.0".into());
    s.set_release_required(true);
    s.set_active(1);
    settle(&app);
    log.borrow_mut().clear();
    for key in ["x", tab.as_str(), enter.as_str()] {
        press(key);
    }
    assert_eq!(s.get_link(), "");
    assert!(log.take().is_empty(), "a transfer is still running");
    // The menu bar still works, but no form may open behind the prompt.
    s.invoke_options();
    s.set_shared_link(link.into());
    s.invoke_open_shared();
    settle(&app);
    assert!(!s.get_opened() && s.get_shared_link() == link);
    s.set_shared_link("".into());
    s.set_active(0);
    s.set_sending("Guide".into());
    settle(&app);
    press(&enter);
    assert!(log.take().is_empty(), "a download is still being sent");
    s.set_sending("".into());
    settle(&app);
    // An ink ring would disappear on this filled button.
    let frame = |keyboard: bool| {
        app.global::<Flow>().set_keyboard(keyboard);
        settle(&app);
        app.window().take_snapshot().unwrap().as_bytes().to_vec()
    };
    assert!(frame(false) != frame(true), "the focus is not visible");
    press(&enter);
    assert_eq!(log.take(), ["update"]);
    s.set_release_required(false);
    settle(&app);
    control("n");
    assert!(s.get_opened(), "the shortcuts stopped after the prompt");
    press(&escape);

    // Most tenths have no exact 32-bit value.
    for (typed, accepted) in [("50.1", true), ("99.9", true), ("50.11", false)] {
        s.set_setting(Setting::Speed);
        settle(&app);
        control("a");
        log.borrow_mut().clear();
        for key in typed.chars() {
            press(&key.to_string());
        }
        press(&enter);
        assert_eq!(s.get_setting() == Setting::None, accepted, "{typed}");
        assert_eq!(log.take().len(), usize::from(accepted), "{typed}");
        s.invoke_cancel_setting();
        settle(&app);
    }

    // The fields that reach the clipboard take no focus, but still work.
    app.invoke_copy_link(link.into());
    app.invoke_paste_link();
    assert_eq!(s.get_link(), link);
}

fn a_long_press_menu_opens_at_the_finger_on_tablets() {
    let app = App::new().unwrap();
    let s = app.global::<Session>();
    s.set_sample(true);
    s.set_mobile_storage(true);
    let opened = Rc::new(RefCell::new(Vec::new()));
    let log = opened.clone();
    s.on_act(move |key, id| log.borrow_mut().push((key, id.to_string())));
    s.set_rows(
        [Transfer {
            id: "Guide".into(),
            title: "Guide".into(),
            tail: ".pdf".into(),
            status: TransferStatus::Paused,
            primary: ActionId::Resume,
            group: TransferGroup::Paused,
            ..Default::default()
        }]
        .as_slice()
        .into(),
    );
    s.set_total(1);
    s.set_list_height(160.);
    app.window().set_size(LogicalSize::new(1024., 768.));
    app.show().unwrap();
    settle(&app);
    let position = LogicalPosition::new(s.get_row_left() + 200., s.get_row_origin() + 30.);
    let button = PointerEventButton::Left;
    app.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    app.window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    settle(&app);
    assert_eq!(opened.take(), [(ActionId::Menu, "Guide".to_owned())]);
    assert!((s.get_menu_x() - position.x).abs() < 1.);
    assert!((s.get_menu_y() - position.y).abs() < 1.);
}

//! Desktop context menus must leave the opening pointer outside every action.
#![cfg(debug_assertions)]
use bododownload_slint::{
    commands, ActionId, App, Flow, PanelId, Session, Transfer, TransferGroup, TransferStatus,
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

#[test]
fn right_click_keeps_delete_away_from_pointer_even_when_menu_flips() {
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

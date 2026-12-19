//! Drive the actual drawer and phone pages using the controls' accessible labels.
#![cfg(debug_assertions)]
use bododownload_slint::{App, Flow, Peer, Section, Session, Setting, Transfer};
use i_slint_backend_testing::{
    mock_elapsed_time, ElementHandle, TestingBackend, TestingBackendOptions,
};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, LogicalSize};
use std::{cell::RefCell, rc::Rc, time::Duration};

#[test]
fn settings_controls_and_back_navigation() {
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
    let actions = Rc::new(RefCell::new(Vec::new()));
    let log = actions.clone();
    let weak = app.as_weak();
    s.on_act(move |cmd, value| {
        let app = weak.unwrap();
        let s = app.global::<Session>();
        match cmd.as_str() {
            "limit" => s.set_limit(value.parse().unwrap()),
            "speed" => s.set_speed_limit(value.parse().unwrap()),
            "filter" | "pause-all" | "resume-paused" => (),
            _ => panic!("Unexpected action {cmd}"),
        }
        log.borrow_mut().push((cmd.to_string(), value.to_string()));
    });
    let log = actions.clone();
    s.on_network(move |cmd, _| log.borrow_mut().push(("network".into(), cmd.to_string())));
    let log = actions.clone();
    s.on_browser(move |cmd| log.borrow_mut().push(("browser".into(), cmd.to_string())));
    app.show().unwrap();
    let settle = || {
        for ms in [0, 500] {
            mock_elapsed_time(Duration::from_millis(ms));
            app.window().take_snapshot().unwrap();
        }
    };
    let center = |label: &str| {
        let control = ElementHandle::find_by_accessible_label(&app, label)
            .next()
            .unwrap_or_else(|| panic!("Missing {label} on {}", s.get_panel()));
        let origin = control.absolute_position();
        let size = control.size();
        LogicalPosition::new(origin.x + size.width / 2., origin.y + size.height / 2.)
    };
    let tap = |position| {
        let button = PointerEventButton::Left;
        app.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        app.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        app.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        settle();
    };
    let click = |label: &str| tap(center(label));
    let swipe_down = |close: &str| {
        let mut position = center(close);
        position.x -= 120.;
        let button = PointerEventButton::Left;
        app.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        for _ in 0..4 {
            position.y += 32.;
            mock_elapsed_time(Duration::from_millis(16));
            app.window()
                .dispatch_event(WindowEvent::PointerMoved { position });
            app.window().take_snapshot().unwrap();
        }
        app.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        settle();
    };
    let key = |text: slint::SharedString| {
        app.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        app.window()
            .dispatch_event(WindowEvent::KeyReleased { text });
    };
    for (width, height, mobile) in [(1200., 780., false), (320., 690., true)] {
        s.set_browser_enabled(!mobile);
        s.set_mobile_storage(mobile);
        app.window().set_size(LogicalSize::new(width, height));
        settle();
        s.invoke_show("Settings".into());
        settle();
        s.set_speed_limit(0.);
        s.set_limit(3);
        s.set_connections(8);
        actions.borrow_mut().clear();
        let overview = || {
            assert!(s.get_opened());
            assert_eq!(s.get_panel(), "Settings");
            assert_eq!(s.get_setting(), Setting::None);
        };
        let original = center("Speed limit");
        click("Downloads at once");
        assert_eq!(s.get_setting(), Setting::Downloads);
        click("4");
        overview();
        click("Speed limit");
        click("50 MB/s");
        overview();
        assert_eq!(
            &*actions.borrow(),
            &[("limit".into(), "4".into()), ("speed".into(), "50".into())]
        );
        click("Speed limit");
        if mobile {
            click("Custom Speed limit");
        }
        for input in ["2", ".", "5"] {
            key(input.into());
        }
        assert_eq!(s.get_speed_limit(), 50.);
        key(Key::Return.into());
        settle();
        overview();
        assert_eq!(s.get_speed_limit(), 2.5);
        click("Speed limit");
        let field = ElementHandle::find_by_accessible_label(&app, "Custom Speed limit")
            .next()
            .unwrap();
        assert_eq!(field.accessible_value().as_deref(), Some("2.5"));
        assert!(ElementHandle::find_by_accessible_label(&app, "Apply")
            .next()
            .is_none());
        click("Unlimited");
        assert_eq!(s.get_speed_limit(), 0.);
        click("Speed limit");
        click("Custom Speed limit");
        key("7".into());
        click("10 MB/s");
        assert_eq!(s.get_speed_limit(), 10.);
        assert_eq!(
            actions.borrow().len(),
            5,
            "preset must not also save a draft"
        );

        click("Connections per file");
        click("Custom Connections per file");
        key("9".into());
        key(Key::Escape.into());
        settle();
        overview();
        assert_eq!(s.get_connections(), 8);
        click("Connections per file");
        click("Custom Connections per file");
        key("9".into());
        click("Close Connections per file");
        overview();
        assert_eq!(s.get_connections(), 9);
        click("Connections per file");
        // Reserve space for a mobile keyboard or a short desktop window.
        app.window().set_size(LogicalSize::new(width, 320.));
        settle();
        let field = center("Custom Connections per file");
        assert!(field.y < 320. && field.y > center("Close Connections per file").y);
        app.window().set_size(LogicalSize::new(width, height));
        settle();
        click("16");
        assert_eq!(s.get_connections(), 16);

        click("Downloads at once");
        click("Custom Downloads at once");
        key("2".into());
        key("1".into());
        key(Key::Return.into());
        settle();
        assert_eq!(s.get_setting(), Setting::Downloads);
        click("Close Downloads at once");
        assert_eq!(s.get_limit(), 4);
        click("Downloads at once");
        click("Custom Downloads at once");
        key("6".into());
        tap(original);
        overview();
        assert_eq!(s.get_limit(), 6);
        assert_eq!(center("Speed limit"), original);

        click("Speed limit");
        click("Custom Speed limit");
        key("3".into());
        key(".".into());
        swipe_down("Close Speed limit");
        overview();
        assert_eq!(
            s.get_speed_limit(),
            10.,
            "incomplete decimals must not change the limit"
        );
        click("Speed limit");
        click("Custom Speed limit");
        key("8".into());
        swipe_down("Close Speed limit");
        overview();
        assert_eq!(s.get_speed_limit(), 8.);

        click("Mode");
        click("Dark");
        overview();
        assert_eq!(app.global::<Flow>().get_appearance(), "dark");
        click("Theme");
        click("Lime");
        overview();
        assert_eq!(app.global::<Flow>().get_appearance(), "light");
        if mobile {
            assert!(
                ElementHandle::find_by_accessible_label(&app, "Browser extension")
                    .next()
                    .is_none()
            );
        } else {
            click("Browser extension");
            click("Connect");
            assert_eq!(actions.borrow().last().unwrap().1, "register");
            s.set_browsers("Works with Chrome".into());
            s.set_extension_store(true);
            s.set_extension_folder("/sample/path".into());
            settle();
            click("Chrome Web Store");
            click("Open Chrome Web Store");
            assert_eq!(actions.borrow().last().unwrap().1, "extension");
            click("Included folder");
            click("Show folder");
            assert_eq!(actions.borrow().last().unwrap().1, "extension-folder");
            key(Key::Escape.into());
            settle();
            assert_eq!(s.get_panel(), "Settings");
        }
        click("Devices");
        click("Send and receive");
        assert_eq!(actions.borrow().last().unwrap().1, "enable");
        click("Pair a device");
        assert_eq!(s.get_panel(), "Pair a device");
        s.set_code("example".into());
        s.invoke_dismiss();
        settle();
        assert_eq!(s.get_setting(), Setting::Devices);
        assert!(s.get_code().is_empty());
        s.invoke_dismiss();
        settle();
        overview();
        click(if mobile { "Back" } else { "Close" });
        assert!(!s.get_opened());
    }

    // The queue and the form reuse these sheets without opening Settings.
    s.set_groups(
        [Section {
            name: "Downloading".into(),
            count: 2,
            ..Default::default()
        }]
        .as_slice()
        .into(),
    );
    s.set_total(2);
    s.set_active(2);
    s.set_list_height(190.);
    s.set_phone_height(180.);
    s.set_targets(
        [Peer {
            id: "phone".into(),
            name: "Design studio Android phone - 02".into(),
            phone: true,
            outgoing: true,
            ..Default::default()
        }]
        .as_slice()
        .into(),
    );
    for (width, mobile) in [(1200., false), (320., true)] {
        s.set_mobile_storage(mobile);
        app.window().set_size(LogicalSize::new(width, 760.));
        settle();
        if !mobile {
            let spot = center("Pause all");
            click("Pause all");
            assert_eq!(actions.borrow().last().unwrap().0, "pause-all");
            s.set_active(0);
            s.set_resumable(true);
            settle();
            assert_eq!(spot, center("Resume all"));
            click("Resume all");
            assert_eq!(actions.borrow().last().unwrap().0, "resume-paused");
            s.set_active(2);
        }
        s.set_limit(3);
        settle();
        click("Downloads at once");
        assert_eq!(s.get_setting(), Setting::Downloads);
        click("4");
        assert_eq!(s.get_limit(), 4);
        assert!(!s.get_opened());
        s.set_connections(8);
        s.invoke_options();
        settle();
        click("Download on");
        click("Design studio Android phone - 02");
        assert_eq!(s.get_target(), "phone");
        assert!(s.get_opened());
        click("Download on");
        click(if mobile {
            "This device"
        } else {
            "This computer"
        });
        assert!(s.get_target().is_empty());
        click("Download options");
        click("Connections");
        click("16");
        assert_eq!(s.get_streams(), 16);
        assert_eq!(s.get_connections(), 8);
        click("Connections");
        click("Custom Connections");
        key("3".into());
        key("2".into());
        s.invoke_dismiss();
        settle();
        assert_eq!(s.get_streams(), 32);
        assert_eq!(s.get_connections(), 8);
        assert!(s.get_opened());
        s.invoke_dismiss();
        settle();
    }
    s.set_complete(1);
    s.set_ready(true);
    settle();
    for (choice, field, desc) in [
        ("Name, A–Z", "Name", false),
        ("Name, Z–A", "Name", true),
        ("Smallest first", "Size", false),
        ("Largest first", "Size", true),
        ("Oldest first", "Finished", false),
        ("Newest first", "Finished", true),
    ] {
        click("Sort by");
        click(choice);
        assert_eq!(s.get_sort(), field);
        assert_eq!(s.get_descending(), desc);
        assert_eq!(s.get_setting(), Setting::None);
        assert_eq!(actions.borrow().last().unwrap().0, "filter");
    }
    s.set_detail(Transfer {
        state: "Failed".into(),
        ..Default::default()
    });
    s.invoke_show("Details".into());
    settle();
    center("Retry");
    s.set_deleting(1);
    s.invoke_show("Delete downloads?".into());
    settle();
    center("Remove");
    click("Also delete the files");
    center("Delete file");
    s.set_deleting(2);
    settle();
    center("Delete files");
    s.invoke_dismiss();
    settle();

    // Enter/Escape in the browser sheet must never accept or cancel the offer.
    s.set_mobile_storage(false);
    s.set_compact(true);
    s.set_more_options(true);
    s.set_streams(8);
    app.window().set_size(LogicalSize::new(420., 644.));
    settle();
    actions.borrow_mut().clear();
    click("Connections");
    key("5".into());
    assert_eq!(s.get_setting_draft(), 5.);
    key(Key::Escape.into());
    settle();
    assert_eq!(s.get_setting(), Setting::None);
    assert_eq!(s.get_streams(), 8);
    click("Connections");
    key("3".into());
    key("2".into());
    key(Key::Return.into());
    settle();
    assert_eq!(s.get_streams(), 32);
    assert_eq!(s.get_setting(), Setting::None);
    assert!(actions.borrow().is_empty());
}

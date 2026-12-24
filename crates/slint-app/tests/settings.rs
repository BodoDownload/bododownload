//! Drive the actual drawer and phone pages using the controls' accessible labels.
#![cfg(debug_assertions)]
use bododownload_slint::{
    ActionId, App, Flow, Interaction, NetworkAction, PanelId, Peer, Section, Session, Setting,
    Transfer, TransferGroup, TransferStatus,
};
use i_slint_backend_testing::{
    mock_elapsed_time, AccessibleRole, ElementHandle, TestingBackend, TestingBackendOptions,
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
        let action = match cmd {
            ActionId::Limit => {
                s.set_limit(value.parse().unwrap());
                "limit"
            }
            ActionId::Speed => {
                s.set_speed_limit(value.parse().unwrap());
                "speed"
            }
            ActionId::Filter => "filter",
            ActionId::SetConnections => "set-connections",
            ActionId::PauseAll => "pause-all",
            ActionId::ResumePaused => "resume-paused",
            _ => panic!("Unexpected action {cmd:?}"),
        };
        log.borrow_mut()
            .push((action.to_owned(), value.to_string()));
    });
    let network = Rc::new(std::cell::Cell::new(None));
    let last = network.clone();
    s.on_network(move |cmd, _| last.set(Some(cmd)));
    let log = actions.clone();
    s.on_browser(move |cmd| {
        use bododownload_slint::BrowserAction;
        let action = match cmd {
            BrowserAction::Extension => "extension",
            BrowserAction::ExtensionFolder => "extension-folder",
            BrowserAction::Register => "register",
            _ => panic!("unexpected browser command {cmd:?}"),
        };
        log.borrow_mut().push(("browser".into(), action.to_owned()));
    });
    app.show().unwrap();
    let frame = |ms| {
        mock_elapsed_time(Duration::from_millis(ms));
        app.window().take_snapshot().unwrap();
    };
    let settle = || {
        frame(0);
        frame(500);
    };
    let center = |label: &str| {
        let control = ElementHandle::find_by_accessible_label(&app, label)
            .next()
            .unwrap_or_else(|| panic!("Missing {label} on {:?}", s.get_panel()));
        let origin = control.absolute_position();
        let size = control.size();
        LogicalPosition::new(origin.x + size.width / 2., origin.y + size.height / 2.)
    };
    let press_and_release = |position| {
        let button = PointerEventButton::Left;
        app.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        app.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        app.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
    };
    let tap = |position| {
        press_and_release(position);
        settle();
    };
    let click = |label: &str| tap(center(label));
    let swipe_down = |close: &str, step: f32, interval| {
        let mut position = center(close);
        position.x -= 120.;
        let button = PointerEventButton::Left;
        app.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        for _ in 0..4 {
            position.y += step;
            mock_elapsed_time(Duration::from_millis(interval));
            app.window()
                .dispatch_event(WindowEvent::PointerMoved { position });
            app.window().take_snapshot().unwrap();
            assert!(
                (center(close).y - position.y).abs() < 1.,
                "sheet must follow the finger"
            );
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
        let queue_visible = || {
            ElementHandle::find_by_accessible_label(&app, "More download options")
                .next()
                .is_some()
        };
        assert!(queue_visible());
        s.invoke_show(PanelId::Settings);
        frame(0);
        frame(64);
        assert!(queue_visible(), "the queue is exposed during entry");
        settle();
        assert_eq!(
            queue_visible(),
            !mobile,
            "only a phone page covers the queue"
        );
        s.set_speed_limit(0.);
        s.set_limit(3);
        s.set_connections(8);
        actions.borrow_mut().clear();
        let overview = || {
            assert!(s.get_opened());
            assert_eq!(s.get_panel(), PanelId::Settings);
            assert_eq!(s.get_setting(), Setting::None);
        };
        // The updater is an action inside Settings. A click must neither
        // open a sheet nor initiate a second check while a check is pending.
        let checks = Rc::new(std::cell::Cell::new(0));
        let calls = checks.clone();
        s.on_check_updates(move || calls.set(calls.get() + 1));
        s.set_update_status("Up to date".into());
        app.window().set_size(LogicalSize::new(width, 1100.));
        settle();
        // A zero-size Slint path can still paint at its intrinsic size on
        // Android. Only rows that open sheets should create a chevron.
        let icons_in_row = |label: &str| {
            let y = center(label).y;
            ElementHandle::find_by_element_type_name(&app, "SettingGlyph")
                .filter(|icon| {
                    (icon.absolute_position().y + icon.size().height / 2. - y).abs() < 1.
                })
                .count()
        };
        assert_eq!(icons_in_row("Download hours"), 2);
        assert_eq!(icons_in_row("Check for updates"), 1);
        click("Check for updates");
        assert_eq!(checks.get(), 1);
        overview();
        assert!(!s.get_release_modal());
        s.set_update_locked(true);
        click("Check for updates");
        assert_eq!(checks.get(), 1);
        s.set_update_locked(false);
        if !mobile {
            s.set_update_title("Update downloaded".into());
            s.set_update_status("Restart now".into());
            settle();
            click("Update downloaded");
            assert_eq!(checks.get(), 2);
            assert!(!s.get_release_modal());
            overview();
            s.set_update_title("Check for updates".into());
        }
        s.set_update_status("".into());
        // Both app stores require this link inside the app, with or without an updater.
        let opened = Rc::new(std::cell::Cell::new(0));
        let calls = opened.clone();
        s.on_open_privacy(move || calls.set(calls.get() + 1));
        settle();
        click("Privacy policy");
        assert_eq!(opened.get(), 1);
        overview();
        app.window().set_size(LogicalSize::new(width, height));
        settle();
        let original = center("Speed limit");
        click("Downloads at once");
        assert_eq!(s.get_setting(), Setting::Downloads);
        // Commit on release, but let the same sheet travel out of view.
        let close = "Close Downloads at once";
        let start = center(close).y;
        press_and_release(center("4"));
        frame(0);
        overview();
        assert_eq!(s.get_limit(), 4);
        assert_eq!(center(close).y, start);
        frame(48);
        let early = center(close).y;
        assert!(early > start && early < start + (height - start) * 0.25);
        frame(112);
        let middle = center(close).y;
        assert!(middle > early && middle < height);
        settle();
        assert!(ElementHandle::find_by_accessible_label(&app, close)
            .next()
            .is_none());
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
        // iOS reports the frame of its keyboard, and moves it below the window to hide it.
        let below = center("Close Connections per file");
        let keyboard = |y| {
            app.window().set_virtual_keyboard(
                LogicalPosition::new(0., y),
                LogicalSize::new(width, 300.),
                i_slint_core::InternalToken,
            );
            settle();
            center("Close Connections per file")
        };
        if width < 840. {
            assert_eq!(keyboard(height - 300.).y, below.y - 300.);
        }
        assert_eq!(keyboard(height), below, "a hidden keyboard kept its space");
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
        let origin = center("Close Speed limit");
        swipe_down("Close Speed limit", 3., 48);
        assert_eq!(s.get_setting(), Setting::Speed);
        assert_eq!(center("Close Speed limit"), origin);
        swipe_down("Close Speed limit", 32., 16);
        overview();
        assert_eq!(
            s.get_speed_limit(),
            10.,
            "incomplete decimals must not change the limit"
        );
        click("Speed limit");
        click("Custom Speed limit");
        key("8".into());
        let origin = center("Close Speed limit");
        swipe_down("Close Speed limit", 3., 48);
        assert_eq!(s.get_setting(), Setting::Speed);
        assert_eq!(center("Close Speed limit"), origin);
        swipe_down("Close Speed limit", 32., 16);
        overview();
        assert_eq!(s.get_speed_limit(), 8.);

        let flow = app.global::<Flow>();
        flow.set_reduced(true);
        click("Mode");
        let mode = center("Close Mode");
        press_and_release(center("Dark"));
        frame(0);
        frame(48);
        assert_eq!(center("Close Mode"), mode, "reduced motion only fades");
        settle();
        flow.set_reduced(false);
        overview();
        assert_eq!(app.global::<Flow>().get_appearance(), "dark");
        // Resolve the surface's color for each theme before blending.
        // Switching between dark, glass and light must start on the old pixel.
        for name in ["Aurora", "Lime"] {
            click("Theme");
            let paper = || flow.get_t().settings_paper;
            let before = paper();
            let start = center("Close Theme");
            press_and_release(center(name));
            frame(0);
            overview();
            assert_eq!(center("Close Theme"), start);
            assert_eq!(paper(), before);
            assert_eq!(flow.get_theme().name, name);
            frame(64);
            let intermediate = paper();
            assert!(center("Close Theme").y > start.y);
            settle();
            assert_eq!(flow.get_theme().colors.settings_paper, paper());
            assert_eq!(queue_visible(), !mobile);
            assert_ne!(intermediate, before);
            assert_ne!(intermediate, paper());
        }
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
            assert_eq!(s.get_panel(), PanelId::Settings);
        }
        click("Devices");
        let shows = |label: &str| {
            ElementHandle::find_by_accessible_label(&app, label)
                .next()
                .is_some()
        };
        // A missing folder keeps receiving off, so it must stay replaceable here.
        assert!(!shows("Choose folder"));
        s.set_receive_folder("/Volumes/Backup".into());
        settle();
        assert_eq!(shows("Choose folder"), !mobile);
        s.set_receive_folder("".into());
        let problem = "Receiving starts when you connect to a local network.";
        s.set_receiving(true);
        s.set_receive_problem(problem.into());
        settle();
        assert!(shows(problem));
        s.set_receiving(false);
        s.set_receive_problem("".into());
        settle();
        click("Send and receive");
        assert_eq!(network.take(), Some(NetworkAction::Enable));
        click("Pair a device");
        assert_eq!(s.get_panel(), PanelId::PairDevice);
        click("Show my code");
        assert_eq!(network.take(), Some(NetworkAction::Invite));
        assert!(shows("Copy code"));
        assert!(!shows("Let it reuse files already here"));
        s.set_code("example".into());
        s.invoke_dismiss();
        settle();
        assert_eq!(s.get_setting(), Setting::Devices);
        assert!(s.get_code().is_empty());
        s.invoke_dismiss();
        settle();
        overview();
        press_and_release(center(if mobile { "Back" } else { "Close" }));
        frame(0);
        frame(64);
        assert!(queue_visible(), "the queue must draw during the slide back");
        settle();
        assert!(!s.get_opened());
    }

    // The queue and the form reuse these sheets without opening Settings.
    s.set_groups(
        [Section {
            name: "Downloading".into(),
            group: TransferGroup::Active,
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
        s.set_pausable(true);
        settle();
        let spot = center("Pause all");
        click("Pause all");
        assert_eq!(actions.borrow().last().unwrap().0, "pause-all");
        s.set_active(0);
        s.set_pausable(false);
        s.set_resumable(true);
        settle();
        assert_eq!(spot, center("Resume all"));
        click("Resume all");
        assert_eq!(actions.borrow().last().unwrap().0, "resume-paused");
        s.set_resumable(false);
        settle();
        assert!(
            app.global::<Interaction>().get_tooltip().is_empty(),
            "stale tooltip: {}",
            app.global::<Interaction>().get_tooltip()
        );
        assert!(!ElementHandle::find_by_accessible_label(&app, "Resume all")
            .any(|el| el.accessible_role() == Some(AccessibleRole::Button)));
        s.set_active(2);
        s.set_pausable(true);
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
        id: "job".into(),
        can_set_connections: true,
        title: "Project archive".into(),
        tail: ".zip".into(),
        received: "9 GB received".into(),
        request_mode: "Parallel ranges".into(),
        kind: "Archive".into(),
        host: "example.com".into(),
        location: "Downloads".into(),
        state: "Failed".into(),
        status: TransferStatus::Failed,
        primary: ActionId::Retry,
        ..Default::default()
    });
    s.invoke_show(PanelId::Details);
    settle();
    center("Retry");
    s.set_detail(Transfer {
        status: TransferStatus::Downloading,
        state: "Downloading".into(),
        primary: ActionId::Pause,
        connections: 4,
        ..s.get_detail()
    });
    for (width, mobile) in [(1200., false), (320., true)] {
        s.set_mobile_storage(mobile);
        app.window().set_size(LogicalSize::new(width, 690.));
        s.invoke_show(PanelId::Details);
        settle();
        click("Connections");
        assert_eq!(s.get_setting(), Setting::DetailConnections);
        click("16");
        assert_eq!(s.get_detail_override(), 16);
        assert_eq!(s.get_connections(), 8);
        assert_eq!(
            actions.borrow().last().unwrap(),
            &("set-connections".into(), "job".into())
        );
        click("Connections");
        click("Custom Connections");
        key("5".into());
        key(Key::Escape.into());
        settle();
        assert_eq!(s.get_detail_override(), 16);
        click("Connections");
        click("Use default (8)");
        assert_eq!(s.get_detail_override(), 0);
        assert_eq!(s.get_panel(), PanelId::Details);
        s.set_deleting(1);
        s.invoke_show(PanelId::ConfirmRemoval);
        settle();
        center("Remove");
        let title = "Also delete the files";
        let option = ElementHandle::find_by_accessible_label(&app, title)
            .next()
            .unwrap();
        assert_eq!(option.accessible_role(), Some(AccessibleRole::Checkbox));
        assert_eq!(option.accessible_checked(), Some(false));
        assert!(option.size().height >= 44.);
        // The mark and the label are one target. Neither confirms deletion.
        let x = option.absolute_position().x;
        let y = center(title).y;
        tap(LogicalPosition::new(x + 10., y));
        assert_eq!(option.accessible_checked(), Some(true));
        center("Delete file");
        tap(LogicalPosition::new(x + 60., y));
        assert!(!s.get_delete_files());
        center("Remove");
        s.set_deleting(2);
        option.invoke_accessible_default_action();
        settle();
        center("Delete files");
        assert!(s.get_opened());
        option.invoke_accessible_default_action();
        click("Cancel");
        assert!(!s.get_opened());
    }

    // Enter/Escape in the browser sheet must never accept or cancel the offer.
    s.set_mobile_storage(false);
    s.set_compact(true);
    bododownload_slint::projection::connect_folders(&s);
    s.set_offer_url("https://example.invalid/download?id=7".into());
    s.set_preview_name("download".into());
    s.set_filename("".into());
    s.set_exact_folder(false);
    assert_eq!(s.get_save_summary(), "Sorted by file type");
    assert_eq!(s.get_suggested_category(), "");
    s.set_filename("manual.zip".into());
    assert_eq!(s.get_save_summary(), "Saves to Compressed");
    s.set_exact_folder(true);
    s.set_destination("Downloads/Work".into());
    assert_eq!(s.get_save_summary(), "Saves to Work");
    s.set_more_options(true);
    s.set_streams(8);
    app.window().set_size(LogicalSize::new(
        420.,
        bododownload_slint::projection::EXPANDED_OFFER_HEIGHT as f32,
    ));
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
    // The Connections row has the focus again, so one more Return only opens it.
    key(Key::Return.into());
    settle();
    assert!(actions.borrow().is_empty());
    assert_eq!(s.get_setting(), Setting::FileConnections);
}

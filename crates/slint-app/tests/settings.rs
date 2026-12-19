//! Drive the actual drawer and phone pages using the controls' accessible labels.
#![cfg(debug_assertions)]
use bododownload_slint::{App, Flow, Session};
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
    s.set_limit(3);
    s.set_connections(8);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let log = actions.clone();
    s.on_act(move |cmd, value| log.borrow_mut().push((cmd.to_string(), value.to_string())));
    let log = actions.clone();
    s.on_browser(move |cmd| log.borrow_mut().push(("browser".into(), cmd.to_string())));
    app.show().unwrap();
    let settle = || {
        for ms in [0, 500] {
            mock_elapsed_time(Duration::from_millis(ms));
            app.window().take_snapshot().unwrap();
        }
    };
    let click = |label: &str| {
        let control = ElementHandle::find_by_accessible_label(&app, label)
            .next()
            .unwrap_or_else(|| panic!("Missing {label} on {}", s.get_panel()));
        let origin = control.absolute_position();
        let size = control.size();
        let position =
            LogicalPosition::new(origin.x + size.width / 2., origin.y + size.height / 2.);
        let button = PointerEventButton::Left;
        app.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        app.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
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
        actions.borrow_mut().clear();
        click("Increase Downloads at once");
        click("50 MB/s");
        assert_eq!(
            &*actions.borrow(),
            &[("limit".into(), "4".into()), ("speed".into(), "50".into())]
        );
        click("Custom speed limit");
        for input in ["2", ".", "5"] {
            key(input.into());
        }
        key(Key::Return.into());
        settle();
        assert_eq!(actions.borrow().last().unwrap().1, "2.5");
        key(Key::Escape.into());
        settle();
        assert!(!s.get_opened());
        s.invoke_show("Settings".into());
        settle();
        click("No speed limit");
        assert_eq!(actions.borrow().last().unwrap().1, "0");
        click("Increase Connections per file");
        assert_eq!(s.get_connections(), 9);
        click("Decrease Connections per file");
        assert_eq!(s.get_connections(), 8);

        click("Appearance");
        assert_eq!(s.get_panel(), "Appearance");
        click("Dark");
        assert_eq!(app.global::<Flow>().get_appearance(), "dark");
        click("Lime");
        assert_eq!(app.global::<Flow>().get_appearance(), "light");
        click("Back");
        assert_eq!(s.get_panel(), "Settings");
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
            assert_eq!(actions.borrow().last().unwrap().1, "extension");
            click("Show folder");
            assert_eq!(actions.borrow().last().unwrap().1, "extension-folder");
            key(Key::Escape.into());
            settle();
            assert_eq!(s.get_panel(), "Settings");
        }
        click("Devices");
        click("Pair a device");
        assert_eq!(s.get_panel(), "Pair a device");
        s.set_code("example".into());
        s.invoke_dismiss();
        settle();
        assert_eq!(s.get_panel(), "Devices");
        assert!(s.get_code().is_empty());
        if mobile {
            click("Back");
            assert_eq!(s.get_panel(), "Settings");
            click("Back");
        } else {
            click("Close");
        }
        assert!(!s.get_opened());
    }
}

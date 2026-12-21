//! Exercise the published controls without the app, a Session or a runtime.
#![cfg(all(feature = "gallery", debug_assertions))]
use bododownload_slint::{Flow, FlowCatalog};
use i_slint_backend_testing::{
    mock_elapsed_time, ElementHandle, TestingBackend, TestingBackendOptions,
};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, LogicalSize, SharedString};
use std::time::Duration;

#[test]
fn catalog_exercises_wrapping_focus_and_disabled_actions() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        renderer_name: Some("software".into()),
        mock_time: true,
        threading: true,
        ..Default::default()
    })))
    .unwrap();
    let catalog = FlowCatalog::new().unwrap();
    let flow = catalog.global::<Flow>();
    let window = catalog.window();
    catalog.show().unwrap();
    let render = |width| {
        window.set_size(LogicalSize::new(width, 1280.));
        window.take_snapshot().unwrap();
        mock_elapsed_time(Duration::from_millis(500));
        window.take_snapshot().unwrap();
    };
    let control = |label: &str| {
        ElementHandle::find_by_accessible_label(&catalog, label)
            .next()
            .unwrap_or_else(|| panic!("missing {label}"))
    };

    render(900.);
    let copy = control("Enter a label").accessible_value().unwrap();
    let choice = control(&copy);
    let wide = choice.size().height;
    render(300.);
    assert!(choice.size().height > wide);
    let start = control("Start time");
    assert!(start.absolute_position().y >= choice.absolute_position().y + choice.size().height);
    choice.invoke_accessible_default_action();
    assert_eq!(choice.accessible_checked(), Some(true));
    assert_eq!(control("Any time").accessible_checked(), Some(false));

    // Enter moves from the first inline editor to the second. Type through
    // the normal keyboard path to verify the real focus target.
    let position = LogicalPosition::new(
        start.absolute_position().x + start.size().width / 2.,
        start.absolute_position().y + start.size().height / 2.,
    );
    let button = PointerEventButton::Left;
    window.dispatch_event(WindowEvent::PointerPressed { position, button });
    window.dispatch_event(WindowEvent::PointerReleased { position, button });
    let key = |text: SharedString| {
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
    };
    key("2".into());
    key(Key::Return.into());
    key("7".into());
    assert_eq!(start.accessible_value().as_deref(), Some("2"));
    assert_eq!(control("End time").accessible_value().as_deref(), Some("7"));

    let theme = flow.get_index();
    control("Next theme").invoke_accessible_default_action();
    assert_ne!(flow.get_index(), theme);
    control("Previous theme").invoke_accessible_default_action();
    assert_eq!(flow.get_index(), theme);

    for enabled in [true, false, true] {
        for action in ["Download", "Start download", "Delete files"] {
            assert_eq!(control(action).accessible_enabled(), Some(enabled));
        }
        control("Disable primary actions").invoke_accessible_default_action();
    }
    catalog.hide().unwrap();
}

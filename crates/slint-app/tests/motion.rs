//! Opening Settings must fade the scrim from the previous frame. A hidden
//! Slint child can otherwise first evaluate opacity after the panel is open.
use bododownload_slint::{App, Flow, PanelId, Session};
use i_slint_backend_testing::{mock_elapsed_time, TestingBackend, TestingBackendOptions};
use slint::{ComponentHandle, LogicalSize};
use std::time::Duration;

#[test]
fn first_settings_frame_does_not_jump_to_a_dark_scrim() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        renderer_name: Some("software".into()),
        mock_time: true,
        threading: true,
        ..Default::default()
    })))
    .unwrap();
    let app = App::new().unwrap();
    let session = app.global::<Session>();
    session.set_sample(true);
    app.global::<Flow>().set_appearance("light".into());
    app.show().unwrap();
    app.window().set_size(LogicalSize::new(1200., 780.));
    let corner = |ms| {
        mock_elapsed_time(Duration::from_millis(ms));
        app.window().take_snapshot().unwrap().as_bytes()[0]
    };
    corner(0);
    let before = corner(1000);
    session.invoke_show(PanelId::Settings);
    assert_eq!(corner(0), before);
    let during = corner(40);
    let settled = corner(160);
    assert!(before > during && during > settled);
    assert_eq!(corner(120), settled);
    session.invoke_dismiss();
    // Keep the outgoing content mounted while the drawer is sliding out.
    assert!(!session.get_opened());
    assert_eq!(session.get_panel(), PanelId::Settings);
    assert_eq!(corner(0), settled);
    assert_eq!(corner(320), before);
}

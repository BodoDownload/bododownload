//! Measure the real schedule controls before, during and after keyboard input.
#![cfg(debug_assertions)]
use bododownload_slint::{create_app, Flow, Session, Setting};
use i_slint_backend_testing::{
    mock_elapsed_time, ElementHandle, TestingBackend, TestingBackendOptions,
};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, LogicalSize, SharedString};
use std::time::Duration;

fn center(item: &ElementHandle) -> LogicalPosition {
    let p = item.absolute_position();
    let size = item.size();
    LogicalPosition::new(p.x + size.width / 2., p.y + size.height / 2.)
}

#[test]
fn schedule_times_align_and_save_only_complete_ranges() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        renderer_name: Some("software".into()),
        mock_time: true,
        threading: true,
        ..Default::default()
    })))
    .unwrap();
    let app = create_app(tmp.path().join("state"), tmp.path().join("Downloads")).unwrap();
    let s = app.global::<Session>();
    s.set_sample(true);
    app.show().unwrap();
    let window = app.window();
    let settle = || {
        window.take_snapshot().unwrap();
        mock_elapsed_time(Duration::from_millis(500));
        window.take_snapshot().unwrap();
    };
    let label = |name: &str| {
        ElementHandle::find_by_accessible_label(&app, name)
            .next()
            .unwrap_or_else(|| panic!("missing {name}"))
    };
    let part = |id: &str| {
        ElementHandle::find_by_element_id(&app, id)
            .next()
            .unwrap_or_else(|| panic!("missing {id}"))
    };
    let check_layout = || {
        let overnight = label("Overnight");
        let row = part("Schedule::time-row");
        let origin = row.absolute_position();
        assert!((row.size().height - overnight.size().height).abs() < 0.5);
        assert!(origin.y >= overnight.absolute_position().y + overnight.size().height - 0.5);
        let start = label("Start time");
        let end = label("End time");
        let mut right = origin.x;
        for item in [
            &part("Schedule::from-label"),
            &start,
            &part("Schedule::to-label"),
            &end,
        ] {
            assert!(
                (center(item).y - center(&row).y).abs() <= 0.5,
                "off-center time row"
            );
            assert!(
                item.absolute_position().x >= right - 0.5,
                "overlapping controls"
            );
            right = item.absolute_position().x + item.size().width;
        }
        assert!(right <= origin.x + row.size().width + 0.5);
        for field in [start, end] {
            assert!(field.size().height >= 44.);
            assert!(
                field.absolute_position().y >= origin.y + 1.,
                "touches divider"
            );
            assert!(
                field.absolute_position().y + field.size().height <= origin.y + row.size().height
            );
        }
    };
    // A non-overlapping layout can still leave large, variable blanks when a
    // centered time editor is allowed to stretch. Check the painted text too.
    let check_spacing = || {
        let pixels = window.take_snapshot().unwrap();
        let row = part("Schedule::time-row");
        let y = center(&row).y.round() as usize;
        let pixel = |x: usize, y: usize| pixels.as_slice()[y * pixels.width() as usize + x].r;
        let background = pixel(row.absolute_position().x as usize + 3, y);
        let ink = |x| (y - 8..=y + 8).any(|line| pixel(x, line).abs_diff(background) > 65);
        for (caption, input) in [
            ("Schedule::from-label", "Start time"),
            ("Schedule::to-label", "End time"),
        ] {
            let caption = part(caption);
            let input = label(input);
            let x = input.absolute_position().x as usize;
            let last = (caption.absolute_position().x as usize..x)
                .rev()
                .find(|&x| ink(x))
                .expect("visible label");
            let first = (x..x + input.size().width as usize)
                .find(|&x| ink(x))
                .expect("visible time");
            let gap = first - last - 1;
            assert!((6..=18).contains(&gap), "gap before time is {gap}px");
        }
    };
    let tap = |name| {
        let position = center(&label(name));
        let button = PointerEventButton::Left;
        window.dispatch_event(WindowEvent::PointerMoved { position });
        window.dispatch_event(WindowEvent::PointerPressed { position, button });
        window.dispatch_event(WindowEvent::PointerReleased { position, button });
        settle();
    };
    let key = |text: SharedString| {
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
    };
    for (width, mobile, theme) in [(1100., false, "dark"), (320., true, "light")] {
        app.global::<Flow>().set_appearance(theme.into());
        s.set_mobile_storage(mobile);
        window.set_size(LogicalSize::new(width, 740.));
        settle();
        s.invoke_show("Settings".into());
        settle();
        s.set_setting(Setting::Schedule);
        settle();
        check_layout();
        check_spacing();
        tap("Overnight");
        assert_eq!(s.get_hours_start(), "22:00");
        assert_eq!(s.get_hours_end(), "07:00");
        check_spacing();
        tap("Any time");

        tap("Start time");
        for digit in ["2", "1", "3", "0"] {
            key(digit.into());
        }
        key(Key::Return.into());
        for digit in ["0", "6", "4"] {
            key(digit.into());
        }
        settle();
        assert!(s.get_hours_start().is_empty() && s.get_hours_end().is_empty());
        check_layout();
        key("5".into());
        settle();
        assert_eq!(s.get_hours_start(), "21:30");
        assert_eq!(s.get_hours_end(), "06:45");
        assert_eq!(s.get_setting(), Setting::Schedule);
        check_layout();
        tap("Any time");
        assert!(s.get_hours_start().is_empty() && s.get_hours_end().is_empty());
        s.invoke_dismiss();
        settle();
        s.invoke_dismiss();
        settle();
    }
}

//! Check the actual hit areas and editor, including widths between screenshot fixtures.
#![cfg(debug_assertions)]
use bododownload_slint::{App, Flow, PanelId, Session};
use cursor::Cursor;
use i_slint_backend_testing::{
    mock_elapsed_time, AccessibleRole, ElementHandle, TestingBackend, TestingBackendOptions,
};
use slint::{platform::WindowEvent, ComponentHandle, LogicalPosition, LogicalSize, Model};
use std::time::Duration;

#[path = "support/cursor.rs"]
mod cursor;

fn right(item: &ElementHandle) -> f32 {
    item.absolute_position().x + item.size().width
}

fn center_y(item: &ElementHandle) -> f32 {
    item.absolute_position().y + item.size().height / 2.
}

#[track_caller]
fn near(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 0.5,
        "expected {expected}, got {actual}"
    );
}

fn test_app() -> App {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        renderer_name: Some("software".into()),
        mock_time: true,
        threading: false,
        ..Default::default()
    })))
    .unwrap();
    App::new().unwrap()
}

#[test]
fn tile_and_both_lenses_follow_each_theme_on_the_same_mascot() {
    let app = test_app();
    let flow = app.global::<Flow>();
    let session = app.global::<Session>();
    session.set_sample(true);
    app.show().unwrap();
    for (compact, width) in [(false, 900.), (false, 320.), (true, 420.)] {
        session.set_compact(compact);
        app.window().set_size(LogicalSize::new(width, 600.));
        for (i, theme) in flow.get_themes().iter().enumerate() {
            flow.set_choice(i as i32);
            flow.set_appearance(if theme.dark { "dark" } else { "light" }.into());
            mock_elapsed_time(Duration::ZERO);
            app.window().take_snapshot().unwrap();
            mock_elapsed_time(Duration::from_millis(500));
            let frame = app.window().take_snapshot().unwrap();
            let icon = ElementHandle::find_by_accessible_label(&app, "BodoDownload")
                .find(|item| item.computed_opacity() > 0.)
                .expect("visible logo");
            let origin = icon.absolute_position();
            let side = icon.size().width;
            near(side, icon.size().height);
            let rgb = |x: f32, y: f32| {
                let col = (origin.x + side * x) as usize;
                let row = (origin.y + side * y) as usize;
                let p = frame.as_slice()[row * frame.width() as usize + col];
                (p.r, p.g, p.b)
            };
            let brand = theme.colors.brand;
            let color = (brand.red(), brand.green(), brand.blue());
            let case = format!("{} at {width}", theme.name);
            assert_eq!(rgb(0.5, 0.1), color, "tile {case}");
            assert_eq!(rgb(0.5, 0.4), (48, 49, 58), "body {case}");
            for x in [0.41, 0.59] {
                assert_eq!(rgb(x, 0.625), color, "lens {x} {case}");
            }
        }
    }
}

#[test]
fn inline_and_dialog_actions_keep_their_spacing() {
    let app = test_app();
    let session = app.global::<Session>();
    session.set_sample(true);
    app.show().unwrap();
    let render = |width, height| {
        app.window().set_size(LogicalSize::new(width, height));
        app.window().take_snapshot().unwrap();
        mock_elapsed_time(Duration::from_millis(500));
        app.window().take_snapshot().unwrap();
    };
    let button = |label: &str| {
        ElementHandle::find_by_accessible_label(&app, label)
            .find(|item| item.accessible_role() == Some(AccessibleRole::Button))
            .unwrap_or_else(|| panic!("missing button {label}"))
    };
    let hover = |item: &ElementHandle| {
        let position = LogicalPosition::new(right(item) - item.size().width / 2., center_y(item));
        app.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        cursor::current(app.window())
    };
    let url = format!(
        "https://example.invalid/{}.zip",
        "long-file-name".repeat(40)
    );
    for width in [300., 320., 390., 839., 840., 841., 1200.] {
        session.set_mobile_storage(width <= 390.);
        for text in ["", url.as_str()] {
            session.set_link(text.into());
            let height = if width == 300. { 320. } else { 780. };
            render(width, height);
            assert_eq!(app.global::<Flow>().get_phone(), width < 840.);
            let field = ElementHandle::find_by_element_id(&app, "App::paste")
                .next()
                .unwrap();
            let edit = ElementHandle::find_by_accessible_label(&app, "Paste links")
                .find(|item| item.accessible_role() == Some(AccessibleRole::TextInput))
                .expect("missing editable paste field");
            let more = button("More download options");
            let download = button("Download");
            if !text.is_empty() {
                assert_eq!(edit.accessible_value().as_deref(), Some(text));
            }
            assert_eq!(download.accessible_enabled(), Some(!text.is_empty()));
            if !session.get_mobile_storage() {
                assert_eq!(hover(&edit), Cursor::Text);
                assert_eq!(hover(&more), Cursor::Pointer);
                assert_eq!(
                    hover(&download),
                    if text.is_empty() {
                        Cursor::Default
                    } else {
                        Cursor::Pointer
                    }
                );
            }
            near(field.absolute_position().x, width - right(&field));
            assert!(field.absolute_position().x >= 0. && field.absolute_position().y >= 0.);
            assert!(field.absolute_position().y + field.size().height <= height);
            for item in [&edit, &more, &download] {
                near(center_y(item), center_y(&field));
                assert!(item.size().height <= field.size().height);
            }
            assert!(
                edit.size().width >= 100.
                    && edit.absolute_position().x > field.absolute_position().x
            );
            for (item, side) in [(&more, 36.), (&download, 44.)] {
                near(item.size().height, side);
                near(item.size().width, side);
            }
            near(more.absolute_position().x - right(&edit), 12.);
            near(download.absolute_position().x - right(&more), 12.);
            near(right(&field) - right(&download), 6.);
        }
    }

    session.set_deleting(2);
    session.set_delete_files(true);
    session.invoke_show(PanelId::ConfirmRemoval);
    for width in [300., 390., 1200.] {
        render(width, 690.);
        let cancel = button("Cancel");
        let delete = button("Delete files");
        near(center_y(&cancel), center_y(&delete));
        near(cancel.size().width, delete.size().width);
        near(cancel.absolute_position().x, width - right(&delete));
        assert!(delete.absolute_position().x - right(&cancel) >= 11.5);
        assert!(cancel.size().height >= 44. && delete.size().height >= 44.);
    }
    // The warning wraps on a phone and pushes the buttons down.
    session.set_undo_restarts(1);
    for width in [300., 390., 1200.] {
        render(width, 690.);
        let find = |label| {
            ElementHandle::find_by_accessible_label(&app, label)
                .next()
                .unwrap_or_else(|| panic!("missing {label}"))
        };
        let files = find("Also delete the files");
        let warning = find("Undo will start one download from the beginning.");
        let bottom = |item: &ElementHandle| item.absolute_position().y + item.size().height;
        assert!(warning.absolute_position().y >= bottom(&files));
        assert!(warning.size().height > 0. && right(&warning) < width);
        assert!(button("Cancel").absolute_position().y >= bottom(&warning) + 11.5);
        assert!(bottom(&button("Delete files")) < 690.);
    }
    session.set_undo_restarts(0);
    button("Cancel").invoke_accessible_default_action();
    assert!(!session.get_opened());

    session.set_restart_count(2);
    session.invoke_show(PanelId::ConfirmPause);
    for width in [320., 1200.] {
        render(width, 690.);
        let cancel = button("Cancel");
        let pause = button("Pause anyway");
        near(center_y(&cancel), center_y(&pause));
        assert!(pause.absolute_position().x - right(&cancel) >= 11.5);
        assert!(right(&pause) < width);
    }
    button("Cancel").invoke_accessible_default_action();
    assert!(!session.get_opened());
    session.set_compact(true);
    session.set_offer_url(url.into());
    // The compact pair starts shrinking below 324px. Both edges must stay inset.
    for width in [300., 320., 323., 324., 325., 360., 390., 420.] {
        render(width, 644.);
        let cancel = button("Cancel");
        let start = button("Start download");
        near(center_y(&cancel), center_y(&start));
        near(cancel.size().height, 36.);
        near(start.size().height, 36.);
        near(start.absolute_position().x - right(&cancel), 12.);
        near(width - right(&start), 20.);
        assert!(cancel.absolute_position().x >= 19.5);
        assert!((100.0..=112.0).contains(&cancel.size().width));
        assert!((144.0..=160.0).contains(&start.size().width));
        if width >= 324. {
            near(cancel.size().width, 112.);
            near(start.size().width, 160.);
        }
    }

    // Chrome waits for a decision. Only older extensions send a deadline to count down to.
    session.set_from_browser(true);
    session.set_offer_size("1 MB".into());
    session.set_browser_seconds(9);
    for (deadline, source) in [("", "From Chrome"), ("1", "Chrome resumes in 9s")] {
        session.set_deadline(deadline.into());
        render(420., 330.);
        let note = format!("1 MB    {source}");
        assert!(
            ElementHandle::find_by_accessible_label(&app, &note)
                .next()
                .is_some(),
            "missing {note}"
        );
    }
}

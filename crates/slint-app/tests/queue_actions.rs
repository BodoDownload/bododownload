//! Render real rows, Details, and context menus with translated presentation text.
#![cfg(debug_assertions)]
use bododownload_engine::{Download, DownloadState};
use bododownload_slint::{commands, projection, ActionId, App, Command, PanelId, Session};
use i_slint_backend_testing::{
    mock_elapsed_time, ElementHandle, TestingBackend, TestingBackendOptions,
};
use slint::{ComponentHandle, LogicalSize};
use std::{cell::RefCell, rc::Rc, time::Duration};

fn button(app: &App, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(app, label)
        .next()
        .unwrap_or_else(|| panic!("Missing {label}"))
}

fn settle(app: &App) {
    app.window().take_snapshot().unwrap();
    mock_elapsed_time(Duration::from_millis(600));
    app.window().take_snapshot().unwrap();
}

fn rendered_icon(app: &App, command: Command) -> Vec<slint::Rgba8Pixel> {
    let s = app.global::<Session>();
    let label = command.label.clone();
    s.set_commands([command].as_slice().into());
    settle(app);
    let icon = button(app, label.as_str())
        .query_descendants()
        .match_inherits("Glyph")
        .find_first()
        .expect("command icon");
    let origin = icon.absolute_position();
    let size = icon.size();
    let pixels = app.window().take_snapshot().unwrap();
    let mut result = vec![];
    for row in pixels
        .as_slice()
        .chunks_exact(pixels.width() as usize)
        .skip(origin.y.round() as usize)
        .take(size.height.round() as usize)
    {
        let left = origin.x.round() as usize;
        result.extend_from_slice(&row[left..left + size.width.round() as usize]);
    }
    assert!(
        result.windows(2).any(|pair| pair[0] != pair[1]),
        "empty icon"
    );
    result
}

#[test]
fn retry_has_one_identity_across_row_details_and_translated_menu() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        renderer_name: Some("software".into()),
        mock_time: true,
        threading: true,
        ..Default::default()
    })))
    .unwrap();
    let app = App::new().unwrap();
    let s = app.global::<Session>();
    let mut row = projection::transfer(
        &Download {
            id: "file".into(),
            file_name: "Guide.pdf".into(),
            directory: "/files".into(),
            url: "https://example.invalid/Guide.pdf".into(),
            state: DownloadState::Failed,
            bytes_written: 0,
            total_bytes: None,
            speed_bps: 0,
            connections: 0,
            error: None,
            error_code: None,
            added_at_ms: None,
            completed_at_ms: None,
            segments: vec![],
        },
        false,
    );
    row.state = "Translated status".into();
    s.set_sample(true);
    s.set_total(1);
    s.set_list_height(80.);
    s.set_phone_height(80.);
    s.set_rows(std::slice::from_ref(&row).into());
    s.set_detail(row.clone());
    let actions = Rc::new(RefCell::new(Vec::new()));
    let log = actions.clone();
    s.on_act(move |action, id| log.borrow_mut().push((action, id.to_string())));
    app.show().unwrap();
    for (width, phone) in [(1100., false), (390., true)] {
        app.window().set_size(LogicalSize::new(width, 800.));
        s.set_mobile_storage(phone);
        settle(&app);
        button(&app, "Retry Guide.pdf").invoke_accessible_default_action();
        s.invoke_show(PanelId::Details);
        settle(&app);
        button(&app, "Retry").invoke_accessible_default_action();
        s.invoke_dismiss();
        settle(&app);

        let menu = commands::actions(&row, std::slice::from_ref(&row), phone, phone, true);
        let retry = menu.into_iter().find(|c| c.key == ActionId::Retry).unwrap();
        s.invoke_show(PanelId::Actions);
        let expected = rendered_icon(&app, retry.clone());
        let mut translated = retry;
        translated.label = "Try again".into();
        assert!(expected == rendered_icon(&app, translated.clone()));
        button(&app, "Try again").invoke_accessible_default_action();
        assert_eq!(
            actions.take(),
            vec![(ActionId::Retry, "file".to_owned()); 3]
        );
        settle(&app);

        // Details offers a new link only for a stopped download that can use one.
        let refresh = || ElementHandle::find_by_accessible_label(&app, "Refresh link").next();
        s.invoke_show(PanelId::Details);
        settle(&app);
        assert!(refresh().is_none());
        s.set_can_refresh(true);
        settle(&app);
        let link = refresh().unwrap();
        assert_eq!(link.computed_opacity(), 1.);
        assert_eq!(link.size(), button(&app, "Copy link").size());
        let copy = button(&app, "Copy link").absolute_position().x;
        assert!(link.absolute_position().x + link.size().width <= copy);
        link.invoke_accessible_default_action();
        assert_eq!(actions.take(), [(ActionId::Fresh, "file".to_owned())]);
        s.set_can_refresh(false);
        s.invoke_dismiss();
        settle(&app);

        // Verify that we compared the icon, not two identical button backgrounds.
        s.invoke_show(PanelId::Actions);
        translated.key = ActionId::Resume;
        assert!(expected != rendered_icon(&app, translated));
        s.invoke_dismiss();
        settle(&app);
    }
}

//! Run through the production sheet layer with a deterministic frame clock.
//! Regressions here are also caught by the development verification workflow.
#![cfg(debug_assertions)]
use bododownload_slint::{App, Candidate, Flow, Peer, Rule, Session, Setting};
use i_slint_backend_testing::{
    mock_elapsed_time, ElementHandle, TestingBackend, TestingBackendOptions,
};
use slint::{ComponentHandle, LogicalSize};
use std::time::Duration;

#[test]
fn new_sheets_keep_content_and_move_continuously_until_dismissed() {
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
    s.set_detail(bododownload_slint::Transfer {
        id: "partial".into(),
        title: "Studio assets".into(),
        tail: ".zip".into(),
        extension: "zip".into(),
        state: "Paused".into(),
        kind: "Archive".into(),
        percent: 50,
        has_bytes: true,
        received: "6 MB of 12 MB received".into(),
        request_mode: "Parallel ranges".into(),
        host: "assets.studio".into(),
        location: "Archives".into(),
        ..Default::default()
    });
    let flow = app.global::<Flow>();
    flow.set_appearance("light".into());
    app.show().unwrap();
    let frame = |ms| {
        mock_elapsed_time(Duration::from_millis(ms));
        app.window().take_snapshot().unwrap()
    };
    let center = |label: &str| {
        let item = ElementHandle::find_by_accessible_label(&app, label)
            .next()
            .unwrap_or_else(|| panic!("missing {label}"));
        item.absolute_position().y + item.size().height / 2.
    };
    s.set_rules(
        [Rule {
            kind: 1,
            pattern: "pdf".into(),
            folder: "Reading".into(),
        }]
        .as_slice()
        .into(),
    );
    s.set_targets(
        [Peer {
            name: "Office PC".into(),
            address: "Local network".into(),
            ..Default::default()
        }]
        .as_slice()
        .into(),
    );
    s.set_candidates(
        [
            ("Design kit.zip", "assets.studio", true),
            ("Summer.mp4", "film.example", true),
            ("Portfolio.pdf", "Already downloaded", false),
            ("Fonts.zip", "assets.studio", true),
        ]
        .map(|(t, n, c)| Candidate {
            title: t.into(),
            note: n.into(),
            checked: c,
        })
        .as_slice()
        .into(),
    );
    s.set_chosen_links(3);
    s.set_duplicate_action("Open existing file".into());
    s.set_hours_start("22:00".into());
    s.set_hours_end("07:00".into());
    s.set_wifi_only(true);
    s.on_valid_hours(|_, _| true);
    for (width, height) in [(360., 740.), (1100., 760.)] {
        app.window().set_size(LogicalSize::new(width, height));
        frame(0);
        frame(600);
        for (kind, caption, panel) in [
            (Setting::Schedule, "Download hours", "Settings"),
            (Setting::Rules, "Folder rules", "Settings"),
            (Setting::Handoff, "Continue on…", "Details"),
            (Setting::Review, "Review links", ""),
            (Setting::Duplicate, "Already added", "New download"),
        ] {
            let close = format!("Close {caption}");
            if !panel.is_empty() {
                s.invoke_show(panel.into());
            }
            frame(0);
            frame(600);
            if kind == Setting::Handoff {
                assert!(ElementHandle::find_by_accessible_label(&app, caption)
                    .next()
                    .is_some());
            }
            s.set_setting(kind);
            frame(0);
            frame(65);
            let entering = center(&close);
            let image = frame(500);
            let at_rest = center(&close);
            assert!(
                entering > at_rest,
                "{caption} skipped its entrance at {width}"
            );
            assert!(at_rest > 0. && at_rest < height);
            if let Some(dir) = std::env::var_os("BODO_SHEET_SNAPSHOTS") {
                let file = std::path::Path::new(&dir).join(format!("{kind:?}-{width}.png"));
                image::save_buffer(
                    file,
                    image.as_bytes(),
                    image.width(),
                    image.height(),
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
            s.invoke_dismiss();
            frame(0);
            assert_eq!(center(&close), at_rest, "{caption} jumped on dismissal");
            frame(70);
            let early = center(&close);
            frame(70);
            assert!(
                early > at_rest && center(&close) > early,
                "{caption} skipped its exit"
            );
            frame(400);
            assert!(ElementHandle::find_by_accessible_label(&app, &close)
                .next()
                .is_none());
            if s.get_opened() {
                s.invoke_dismiss();
                frame(0);
                frame(500);
            }
        }
    }
}

//! Render the shipping Slint components with bundled fonts, fixed data and mock time.
//! Review intentional changes locally with BODO_UPDATE_VISUALS=1 cargo test
//! --manifest-path crates/slint-app/Cargo.toml --features production,gallery --locked --test visual.
use bododownload_engine::{Download, DownloadState, Settings};
use bododownload_slint::{projection, ActionId, App, Flow, PanelId, Session, Setting};
use i_slint_backend_testing::{mock_elapsed_time, TestingBackend, TestingBackendOptions};
use image::{Rgba, RgbaImage};
use slint::{platform::WindowEvent, ComponentHandle, LogicalSize, Window};
use std::{env, fs, path::Path, time::Duration};

fn populate(s: &Session, ready: bool) {
    let items = [
        (
            "Landscape photography course.zip",
            DownloadState::Downloading,
        ),
        ("Field guide.pdf", DownloadState::Completed),
    ]
    .map(|(name, state)| Download {
        id: name.into(),
        url: "https://example.com/files".into(),
        directory: "Downloads".into(),
        file_name: name.into(),
        state,
        bytes_written: if state == DownloadState::Completed {
            500_000_000
        } else {
            300_000_000
        },
        total_bytes: Some(500_000_000),
        speed_bps: if state == DownloadState::Completed {
            0
        } else {
            2_000_000
        },
        connections: 8,
        error: None,
        error_code: None,
        added_at_ms: None,
        completed_at_ms: None,
        segments: vec![],
    });
    let page = projection::project(
        &items,
        Settings::default(),
        &projection::View {
            ready,
            ..Default::default()
        },
    );
    s.set_total(items.len() as i32);
    s.set_active(page.active);
    s.set_complete(page.complete);
    s.set_pausable(page.can_pause);
    s.set_ready(ready);
    s.set_headline(page.headline.into());
    s.set_headline_em(page.em);
    s.set_clock("15:00".into());
    s.set_rate(page.rate.into());
    s.set_unit(page.unit.into());
    s.set_left(page.left.into());
    s.set_ready_size(projection::units(page.ready_bytes).into());
    s.set_bars(page.bars.as_slice().into());
    s.set_groups(page.sections.as_slice().into());
    s.set_filters(page.filters.as_slice().into());
    s.set_rows(page.rows.as_slice().into());
    s.set_list_height(page.height);
    s.set_phone_height(page.phone_height);
}

fn render(window: &Window, width: u32, height: u32, scale_factor: f32) -> RgbaImage {
    let size = LogicalSize::new(width as f32, height as f32);
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
    window.set_size(size.to_physical(scale_factor));
    window.dispatch_event(WindowEvent::Resized { size });
    // Advance the initial layout, row-entry timer and sheet animations in order.
    for ms in [0, 50, 1500] {
        mock_elapsed_time(Duration::from_millis(ms));
        window.take_snapshot().unwrap();
    }
    let pixels = snapshot(window);
    let physical = size.to_physical(scale_factor);
    assert_eq!(
        (pixels.width(), pixels.height()),
        (physical.width, physical.height)
    );
    pixels
}

fn snapshot(window: &Window) -> RgbaImage {
    let pixels = window.take_snapshot().unwrap();
    RgbaImage::from_raw(pixels.width(), pixels.height(), pixels.as_bytes().to_vec()).unwrap()
}

// Allow a few scattered antialiasing differences between CPUs. A moved label
// or missing icon must fail even on a large screen, so the budget is absolute.
fn difference(expected: &RgbaImage, actual: &RgbaImage) -> Option<RgbaImage> {
    if expected == actual {
        return None;
    }
    let mut changed = 0;
    let diff = RgbaImage::from_fn(
        expected.width().max(actual.width()),
        expected.height().max(actual.height()),
        |x, y| {
            let delta = match (
                expected.get_pixel_checked(x, y),
                actual.get_pixel_checked(x, y),
            ) {
                (Some(a), Some(b)) => {
                    a.0.into_iter()
                        .zip(b.0)
                        .map(|(a, b)| a.abs_diff(b))
                        .max()
                        .unwrap()
                }
                _ => u8::MAX,
            };
            if delta > 8 {
                changed += 1;
            }
            Rgba([delta.saturating_mul(4), 0, 0, 255])
        },
    );
    (expected.dimensions() != actual.dimensions() || changed > 32).then_some(diff)
}

#[test]
fn visual_comparison_catches_a_moved_control() {
    let solid = RgbaImage::from_pixel(320, 690, Rgba([100, 100, 100, 255]));
    let mut shifted = solid.clone();
    for y in 0..44 {
        shifted.put_pixel(15, y, Rgba([102, 100, 100, 255]));
    }
    assert!(difference(&solid, &shifted).is_none());
    for y in 0..44 {
        shifted.put_pixel(15, y, Rgba([200, 200, 200, 255]));
    }
    assert!(difference(&solid, &shifted).is_some());
}

#[cfg(debug_assertions)]
fn interaction_snapshot(app: &App, label: &str, focus: bool) -> RgbaImage {
    use i_slint_backend_testing::ElementHandle;
    use slint::{platform::PointerEventButton, LogicalPosition};
    let control = ElementHandle::find_by_accessible_label(app, label)
        .next()
        .unwrap();
    let p = control.absolute_position();
    let size = control.size();
    let position = LogicalPosition::new(p.x + size.width / 2., p.y + size.height / 2.);
    let window = app.window();
    window.dispatch_event(WindowEvent::PointerMoved { position });
    if focus {
        let button = PointerEventButton::Left;
        window.dispatch_event(WindowEvent::PointerPressed { position, button });
        window.dispatch_event(WindowEvent::PointerReleased { position, button });
    }
    // Show the hover paint before the delayed tooltip or caret blink.
    window.take_snapshot().unwrap();
    mock_elapsed_time(Duration::from_millis(200));
    snapshot(window)
}

#[test]
fn flow_screens() {
    let update = env::var("BODO_UPDATE_VISUALS").as_deref() == Ok("1");
    assert!(
        !update || env::var_os("CI").is_none(),
        "CI cannot update visual baselines"
    );
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        renderer_name: Some("software".into()),
        mock_time: true,
        threading: true,
        ..Default::default()
    })))
    .unwrap();

    let mut failed = vec![];
    let mut check = |name: &str, actual: RgbaImage| {
        let path = Path::new("tests/visual").join(format!("{name}.png"));
        if update {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            actual.save(path).unwrap();
            return;
        }
        let expected = image::open(&path)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
            .into_rgba8();
        if let Some(diff) = difference(&expected, &actual) {
            let dir = Path::new("target/visual-diff");
            fs::create_dir_all(dir).unwrap();
            for (kind, image) in [
                ("actual", &actual),
                ("expected", &expected),
                ("diff", &diff),
            ] {
                image.save(dir.join(format!("{name}-{kind}.png"))).unwrap();
            }
            failed.push(name.to_owned());
        }
    };

    for (screen, theme, width, height, scale) in [
        ("queue", "dark", 390, 844, 1.),
        #[cfg(debug_assertions)]
        ("queue-hover", "dark", 1200, 780, 1.),
        #[cfg(debug_assertions)]
        ("schedule-focus", "dark", 1200, 780, 1.),
        ("ready", "light", 1200, 780, 1.),
        ("add", "light", 390, 844, 1.),
        ("settings", "light", 390, 844, 1.),
        ("update", "dark", 1200, 900, 1.),
        ("speed", "dark", 390, 844, 1.),
        ("pair", "light", 320, 690, 1.),
        ("connect", "light", 320, 690, 1.),
        ("offer", "light", 420, projection::EXPANDED_OFFER_HEIGHT, 1.),
        ("schedule", "light", 320, 690, 1.),
        ("schedule", "dark", 1200, 780, 1.5),
    ] {
        let app = App::new().unwrap();
        app.global::<Flow>().set_appearance(theme.into());
        let s = app.global::<Session>();
        projection::connect_folders(&s);
        s.set_sample(true);
        s.set_mobile_storage(width < 840 && screen != "offer");
        s.set_browser_enabled(!s.get_mobile_storage());
        s.set_limit(3);
        s.set_connections(8);
        s.set_default_dir("Downloads".into());
        populate(&s, screen == "ready");
        match screen {
            "pair" => s.invoke_show(PanelId::PairDevice),
            "connect" => {
                s.set_opened_name("Office Mac".into());
                s.invoke_show(PanelId::ConnectDevice);
            }
            "offer" => {
                s.set_compact(true);
                s.set_destination(s.get_default_dir());
                s.set_preview_kind("Archive".into());
                s.set_streams(8);
                s.set_more_options(true);
                s.set_offer_id("preview".into());
                s.set_offer_url("https://example.com/samples/manual.zip".into());
                s.set_offer_size("46 MB".into());
                s.set_filename("manual.zip".into());
            }
            "settings" | "schedule" | "schedule-focus" | "speed" | "update" => {
                s.invoke_show(PanelId::Settings);
                if screen == "update" {
                    s.set_update_title("Update downloaded".into());
                    s.set_update_status("Restart now".into());
                } else if screen.starts_with("schedule") {
                    s.on_valid_hours(|start, end| start.is_empty() && end.is_empty());
                    s.set_setting(Setting::Schedule);
                } else if screen == "speed" {
                    s.set_setting(Setting::Speed);
                }
            }
            "add" => {
                s.set_link("https://example.com/guide.pdf".into());
                s.invoke_options();
            }
            _ => {}
        }
        app.show().unwrap();
        let frame = render(app.window(), width, height, scale);
        #[cfg(debug_assertions)]
        let frame = match screen {
            "queue-hover" => interaction_snapshot(&app, "More actions", false),
            "schedule-focus" => interaction_snapshot(&app, "End time", true),
            _ => frame,
        };
        check(&format!("{screen}-{width}-{theme}"), frame);
        app.hide().unwrap();
    }
    #[cfg(feature = "gallery")]
    {
        let gallery = bododownload_slint::create_gallery().unwrap();
        gallery.global::<Flow>().set_appearance("light".into());
        gallery.show().unwrap();
        check("gallery-920-light", render(gallery.window(), 920, 820, 1.));
        let session = gallery.global::<Session>();
        session.invoke_act(ActionId::Menu, "sample".into());
        assert!(session.get_message().starts_with("More actions"));
        session.invoke_act(ActionId::Reveal, "sample".into());
        assert!(session.get_message().starts_with("Show in folder"));
        session.invoke_announce("".into(), false);
        session.invoke_schedule("2130".into(), "0645".into(), true, false);
        assert_eq!(session.get_hours_start(), "21:30");
        assert_eq!(session.get_hours_end(), "06:45");
        gallery.global::<Flow>().set_appearance("dark".into());
        check("gallery-320-dark", render(gallery.window(), 320, 690, 1.));
        gallery.hide().unwrap();
    }
    assert!(
        failed.is_empty(),
        "Flow changed on {failed:?}. Review crates/slint-app/target/visual-diff."
    );
}

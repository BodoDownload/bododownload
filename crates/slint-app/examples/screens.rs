//! Capture the same sample data as the Svelte app, without touching the installed queue.
use bododownload_engine::{Download, Settings};
use bododownload_slint::{
    projection::{self, project, View},
    App, Flow, PanelId, Session, Setting,
};
use slint::{ComponentHandle, LogicalSize, Timer};
use std::{fs::File, io::BufWriter, path::PathBuf, time::Duration};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let data = args.next().expect("samples.json");
    let path = PathBuf::from(args.next().expect("output.png"));
    let screen = args.next().unwrap_or_default();
    let items: Vec<Download> = serde_json::from_reader(File::open(data)?)?;
    let ready = screen.contains("ready");
    let phone = screen.contains("phone");
    let motion = screen.contains("motion");
    if std::env::var_os("BODO_NATIVE_SNAPSHOT").is_none() {
        use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
        slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
            renderer_name: Some("software".into()),
            mock_time: motion,
            threading: true,
            ..Default::default()
        })))?;
    } else if motion {
        return Err("Motion frames require the deterministic software renderer".into());
    }
    let app = App::new()?;
    let s = app.global::<Session>();
    let flow = app.global::<Flow>();
    s.set_sample(true);
    projection::connect_folders(&s);
    s.set_mobile_storage(phone && !motion);
    s.set_browser_enabled(!s.get_mobile_storage());
    s.set_browsers("Works with Chrome and Opera GX".into());
    if motion || screen.contains("peers") {
        use bododownload_slint::Peer;
        s.set_peers(
            [
                Peer {
                    id: "d1".into(),
                    name: "Studio Mac".into(),
                    available: "410 GB".into(),
                    outgoing: true,
                    ..Peer::default()
                },
                Peer {
                    id: "d2".into(),
                    name: "Android phone".into(),
                    available: "63 GB".into(),
                    outgoing: true,
                    mutual: true,
                    phone: true,
                    ..Peer::default()
                },
            ]
            .as_slice()
            .into(),
        );
        s.set_receive_folder("Downloads".into());
        s.set_receiving(true);
    }
    s.set_connections(8);
    s.set_default_dir("~/Downloads/BodoDownload".into());
    flow.set_appearance(
        if screen.contains("dark") {
            "dark"
        } else {
            "light"
        }
        .into(),
    );
    let page = project(
        &items,
        Settings::default(),
        &View {
            ready,
            descending: true,
            ..Default::default()
        },
    );
    s.set_total(items.len() as i32);
    s.set_active(page.active);
    s.set_limit(3);
    s.set_complete(page.complete);
    s.set_pausable(page.can_pause);
    s.set_resumable(page.can_resume);
    s.set_ready(ready);
    s.set_headline(page.headline.into());
    s.set_headline_em(page.em);
    s.set_clock("3:00 PM".into());
    s.set_rate(page.rate.into());
    s.set_unit(page.unit.into());
    s.set_left(page.left.into());
    s.set_ready_size(bododownload_slint::projection::units(page.ready_bytes).into());
    s.set_bars(page.bars.as_slice().into());
    s.set_groups(page.sections.as_slice().into());
    s.set_filters(page.filters.as_slice().into());
    s.set_rows(page.rows.as_slice().into());
    s.set_list_height(page.height);
    s.set_phone_height(page.phone_height);
    if screen.contains("pause-warning") {
        s.set_restart_count(1);
        s.invoke_show(PanelId::ConfirmPause);
    }
    if screen.contains("details") {
        s.set_detail(page.rows[0].clone());
        s.set_coverage(
            bododownload_slint::projection::coverage(&items[0])
                .as_slice()
                .into(),
        );
        s.set_can_refresh(page.rows[0].status == bododownload_slint::TransferStatus::Paused);
        s.invoke_show(PanelId::Details);
    }
    if screen.contains("refresh") {
        s.set_detail(page.rows[0].clone());
        s.invoke_show(PanelId::FreshLink);
    }
    if screen.contains("settings") {
        s.invoke_show(PanelId::Settings);
        s.on_valid_hours(|start, end| start.is_empty() && end.is_empty());
        s.set_extension_store(!screen.contains("unpacked"));
        s.set_extension_folder(
            "/Applications/BodoDownload.app/Contents/Resources/BodoDownload Extension".into(),
        );
        for (key, setting) in [
            ("count", Setting::Downloads),
            ("connections", Setting::Connections),
            ("speed", Setting::Speed),
            ("schedule", Setting::Schedule),
            ("mode", Setting::Mode),
            ("appearance", Setting::Theme),
            ("extension", Setting::Browser),
            ("devices", Setting::Devices),
        ] {
            if screen.contains(key) {
                s.set_setting(setting);
                break;
            }
        }
    }
    if screen.contains("add") {
        if screen.contains("category") {
            s.set_link("https://example.com/guide.pdf".into());
        }
        s.invoke_options();
    }
    if screen.contains("browser") {
        s.set_compact(true);
        s.set_destination(s.get_default_dir());
        s.set_preview_kind("Archive".into());
        s.set_streams(8);
        s.set_more_options(screen.contains("expanded"));
        s.set_offer_id("preview".into());
        s.set_offer_url("https://example.com/samples/manual.zip".into());
        s.set_offer_size("46 MB".into());
        s.set_filename("manual.zip".into());
    }
    if screen.contains("pair") {
        s.invoke_show(PanelId::PairDevice);
    }
    if screen.contains("connect") {
        s.set_opened_name("Office Mac".into());
        s.invoke_show(PanelId::ConnectDevice);
    }
    if screen.contains("select") {
        let mut rows = page.rows.clone();
        rows[0].selected = true;
        rows[2].selected = true;
        s.set_chosen(2);
        s.set_selected_pause(true);
        s.set_selected_resume(true);
        s.set_rows(rows.as_slice().into());
    }
    if screen.contains("pending") {
        s.set_pending(
            [bododownload_slint::Pending {
                host: "example.com".into(),
                ..Default::default()
            }]
            .as_slice()
            .into(),
        );
    }
    if screen.contains("menu") {
        let item = &page.rows[0];
        s.set_detail(item.clone());
        let (x, y) = if screen.contains("edge") {
            (1130., 730.)
        } else {
            (720., 485.)
        };
        s.set_menu_x(x);
        s.set_menu_y(y);
        s.set_commands(
            bododownload_slint::commands::actions(item, &page.rows, phone, phone, true)
                .as_slice()
                .into(),
        );
        s.invoke_show(PanelId::Actions);
    }
    app.show()?;
    let size = if screen.contains("browser") {
        LogicalSize::new(
            420.,
            if screen.contains("expanded") {
                bododownload_slint::projection::EXPANDED_OFFER_HEIGHT as f32
            } else {
                330.
            },
        )
    } else if screen.contains("narrow") {
        LogicalSize::new(320., 690.)
    } else if phone {
        LogicalSize::new(390., 844.)
    } else {
        LogicalSize::new(1200., 780.)
    };
    if let Ok(scale) = std::env::var("BODO_SNAPSHOT_SCALE") {
        use slint::platform::WindowEvent;
        let scale_factor = scale.parse::<f32>()?;
        app.window()
            .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
        app.window().set_size(size.to_physical(scale_factor));
        app.window().dispatch_event(WindowEvent::Resized { size });
    } else {
        app.window().set_size(size);
    }
    if motion {
        use i_slint_backend_testing::mock_elapsed_time;
        std::fs::create_dir_all(&path)?;
        mock_elapsed_time(Duration::ZERO);
        let _ = app.window().take_snapshot()?;
        mock_elapsed_time(Duration::from_secs(1));
        let _ = app.window().take_snapshot()?;
        s.invoke_show(PanelId::Settings);
        let layout = if phone { "phone" } else { "desktop" };
        for index in 0..=8 {
            mock_elapsed_time(Duration::from_millis(if index == 0 { 0 } else { 40 }));
            snapshot(&app, path.join(format!("{layout}{}.png", index * 40)));
        }
        app.hide()?;
        return Ok(());
    }
    let weak = app.as_weak();
    Timer::single_shot(Duration::from_millis(850), move || {
        snapshot(&weak.unwrap(), path);
        slint::quit_event_loop().unwrap();
    });
    slint::run_event_loop()?;
    Ok(())
}

fn snapshot(app: &App, path: PathBuf) {
    let pixels = app
        .window()
        .take_snapshot()
        .expect("Slint renderer snapshot");
    let mut encoder = png::Encoder::new(
        BufWriter::new(File::create(path).unwrap()),
        pixels.width(),
        pixels.height(),
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(pixels.as_bytes())
        .unwrap();
}

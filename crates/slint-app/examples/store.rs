//! Render the app panels inside the store screenshots with fixed sample data.
//! `scripts/store-screenshots.py` runs this and places each panel on its picture.
use bododownload_engine::{file_category, Download, DownloadState, Segment, Settings};
use bododownload_slint::{
    projection::{self, project, View},
    App, Flow, PanelId, Peer, Session, Setting,
};
use chrono::{Local, NaiveTime};
use i_slint_backend_testing::{mock_elapsed_time, TestingBackend, TestingBackendOptions};
use slint::{platform::WindowEvent, ComponentHandle, LogicalSize};
use std::{fs::File, io::BufWriter, path::PathBuf, time::Duration};

const MB: u64 = 1_000_000;

/// Folder, logical width and height, and scale of the panel in each picture.
const DEVICES: [(&str, u32, u32, f32); 5] = [
    ("iphone", 390, 777, 3.),
    ("play-phone", 390, 714, 832. / 390.),
    ("ipad", 1140, 840, 2.),
    ("play-tablet", 1140, 840, 2.),
    ("mac", 1140, 698, 2.),
];

fn file(name: &str, state: DownloadState, written: u64, total: u64) -> Download {
    // Ranges finish at different times.
    let share = total / 8;
    let part = (written as f64 / total as f64) * share as f64;
    let segments = [1.45, 0.6, 1.2, 0.85, 1.35, 0.7, 1.05, 0.8]
        .iter()
        .enumerate()
        .map(|(i, weight)| Segment {
            start: i as u64 * share,
            end: (i as u64 + 1) * share,
            written: ((part * weight) as u64).min(share),
        })
        .collect();
    Download {
        id: name.into(),
        url: format!("https://bododownload.com/{name}"),
        directory: file_category(name).folder.into(),
        file_name: name.into(),
        state,
        bytes_written: written,
        total_bytes: Some(total),
        speed_bps: 0,
        connections: 0,
        error: None,
        error_code: None,
        added_at_ms: None,
        completed_at_ms: None,
        segments,
    }
}

fn samples() -> Vec<Download> {
    use DownloadState::{Completed, Downloading, Paused, Queued};
    // Match the clock in the header, whenever this runs.
    let now = Local::now()
        .with_time(NaiveTime::from_hms_opt(19, 39, 0).unwrap())
        .unwrap()
        .timestamp_millis() as u64;
    let mut items = vec![
        Download {
            speed_bps: 38_400_000,
            connections: 7,
            ..file("mountain-maps.iso", Downloading, 4402 * MB, 7100 * MB)
        },
        Download {
            speed_bps: 29_700_000,
            connections: 8,
            ..file("terrain-textures-v2.zip", Downloading, 1369 * MB, 3700 * MB)
        },
        file("field-recordings-winter.flac", Paused, 222 * MB, 426 * MB),
        file("city-model-tiles.tar.zst", Queued, 0, 2700 * MB),
    ];
    for (i, (name, size)) in [
        ("trails-4k.mp4", 1500 * MB),
        ("forest-audio.flac", 426 * MB),
        ("sdk-reference.pdf", 28_400_000),
        ("alpine-trails.zip", 4800 * MB),
        ("design-assets.zip", 840 * MB),
        ("lake-sunrise.mp4", 1200 * MB),
    ]
    .into_iter()
    .enumerate()
    {
        items.push(Download {
            completed_at_ms: Some(now - (15 + 7 * i as u64) * 60_000),
            ..file(name, Completed, size, size)
        });
    }
    items
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(std::env::args().nth(1).expect("output folder"));
    std::fs::create_dir_all(&out)?;
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        renderer_name: Some("software".into()),
        mock_time: true,
        threading: false,
        ..Default::default()
    })))?;
    let items = samples();
    for (device, width, height, scale) in DEVICES {
        for picture in 1..=5 {
            let app = App::new()?;
            fill(&app, device, picture, &items);
            app.show()?;
            let size = LogicalSize::new(width as f32, height as f32);
            let window = app.window();
            window.dispatch_event(WindowEvent::ScaleFactorChanged {
                scale_factor: scale,
            });
            window.set_size(size.to_physical(scale));
            window.dispatch_event(WindowEvent::Resized { size });
            for ms in [0, 50, 1500] {
                mock_elapsed_time(Duration::from_millis(ms));
                window.take_snapshot()?;
            }
            let pixels = window.take_snapshot()?;
            let path = out.join(format!("{device}-{picture:02}.png"));
            let mut encoder = png::Encoder::new(
                BufWriter::new(File::create(path)?),
                pixels.width(),
                pixels.height(),
            );
            encoder.set_color(png::ColorType::Rgba);
            encoder
                .write_header()?
                .write_image_data(pixels.as_bytes())?;
            app.hide()?;
        }
    }
    Ok(())
}

fn fill(app: &App, device: &str, picture: u8, items: &[Download]) {
    let s = app.global::<Session>();
    let mobile = device != "mac";
    let ready = picture == 5;
    let limit: f32 = if picture == 4 { 10. } else { 0. };
    projection::connect_folders(&s);
    s.set_mobile_storage(mobile);
    s.set_ios(matches!(device, "iphone" | "ipad"));
    s.set_browser_enabled(!mobile);
    s.set_browsers("Works with Chrome".into());
    s.set_connections(8);
    s.set_limit(2);
    s.set_speed_limit(limit);
    s.set_default_dir("Downloads/BodoDownload".into());
    let studio = Peer {
        id: "studio".into(),
        name: "Studio".into(),
        available: "410 GB".into(),
        outgoing: true,
        ..Peer::default()
    };
    s.set_peers([studio.clone()].as_slice().into());
    s.set_targets([studio].as_slice().into());
    app.global::<Flow>().set_appearance(
        if matches!(picture, 1 | 4) {
            "light"
        } else {
            "dark"
        }
        .into(),
    );
    let mut items = items.to_vec();
    if limit > 0. {
        items[0].speed_bps = 5_600_000;
        items[1].speed_bps = 4_400_000;
    }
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
    s.set_complete(page.complete);
    s.set_pausable(page.can_pause);
    s.set_resumable(page.can_resume);
    s.set_ready(ready);
    s.set_headline(page.headline.into());
    s.set_headline_em(page.em);
    s.set_clock("19:41".into());
    s.set_rate(page.rate.into());
    s.set_unit(page.unit.into());
    s.set_left(page.left.into());
    s.set_ready_size(projection::units(page.ready_bytes).into());
    s.set_bars(page.bars.as_slice().into());
    s.set_groups(page.sections.as_slice().into());
    s.set_filters(page.filters.as_slice().into());
    let mut rows = page.rows;
    for row in &mut rows {
        // The app writes these from the platform it was built for.
        row.location = match device {
            "mac" => format!("/Users/bodo/Downloads/BodoDownload/{}", row.category),
            "play-phone" | "play-tablet" => format!("Downloads / BodoDownload / {}", row.category),
            _ => format!("Files / BodoDownload / {}", row.category),
        }
        .into();
    }
    s.set_rows(rows.as_slice().into());
    s.set_list_height(page.height);
    s.set_phone_height(page.phone_height);
    match picture {
        2 => {
            s.set_link("https://bododownload.com/valley.zip".into());
            s.invoke_options();
            s.set_target("studio".into());
            s.set_target_name("Studio".into());
        }
        3 => {
            s.set_detail(rows[0].clone());
            s.set_coverage(projection::coverage(&items[0]).as_slice().into());
            s.invoke_show(PanelId::Details);
        }
        4 => {
            s.invoke_show(PanelId::Settings);
            s.set_setting(Setting::Speed);
        }
        _ => {}
    }
}

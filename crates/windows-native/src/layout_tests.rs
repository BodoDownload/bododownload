use crate::{
    draw_queue::Canvas,
    layout::{draw, Command, Layout, Ui},
    native_view::{project, ready, Action, ReadyOptions},
};
use bododownload_engine::{Download, DownloadState};

fn sample(state: DownloadState) -> Download {
    Download {
        id: "keep-id".to_owned(),
        url: "https://example.org/file".into(),
        file_name: "fedora-workstation-43.iso".into(),
        directory: "Downloads".into(),
        state,
        bytes_written: 4_402_000_000,
        total_bytes: Some(7_100_000_000),
        speed_bps: 84_300_000,
        connections: 8,
        error: None,
        error_code: None,
        added_at_ms: Some(1),
        completed_at_ms: None,
        segments: vec![],
    }
}

fn cmd(layout: &Layout, x: f32, y: f32) -> Option<Command> {
    layout
        .hits
        .iter()
        .rev()
        .find(|h| h.contains(x, y))
        .map(|h| h.command.clone())
}

fn pixel(c: &Canvas, stride: usize, x: usize, y: usize) -> [u8; 4] {
    let i = (y * stride + x) * 4;
    c.bgra()[i..i + 4].try_into().unwrap()
}

#[test]
fn desktop_snapshot_preserves_queue_geometry_and_command_identity() {
    assert_eq!(
        crate::layout::input_colors("lime", false),
        (0xffffff, 0x111110)
    );
    let mut c = Canvas::new(1200, 780, 1.);
    let q = project(&[sample(DownloadState::Downloading)], 0, false);
    let ui = Ui {
        limit: 3,
        ..Ui::default()
    };
    let layout = draw(&mut c, 1200., 780., &q, None, &ui);
    assert_eq!(layout.edit, Some([232., 270., 674., 24.]));
    assert_eq!(cmd(&layout, 220., 140.), Some(Command::FullApp));
    assert_eq!(
        cmd(&layout, 984., 420.),
        Some(Command::Row("keep-id".into(), Action::Pause))
    );
    assert_eq!(
        cmd(&layout, 224., 420.),
        Some(Command::Select("keep-id".into()))
    );
    assert_eq!(cmd(&layout, 132., 36.), Some(Command::Ready));
    assert_eq!(pixel(&c, 1200, 0, 0), [0xea, 0xf1, 0xf3, 255]);
    assert_eq!(pixel(&c, 1200, 690, 420), [0x6d, 0xf3, 0xc6, 255]);
    assert_eq!(pixel(&c, 1200, 710, 420), [255; 4]);
    // A redraw must not retain selection, glyphs or progress from earlier frames.
    let original = c.bgra().to_vec();
    draw(
        &mut c,
        1200.,
        780.,
        &q,
        None,
        &Ui {
            theme: "lime-night".into(),
            ..Ui::default()
        },
    );
    assert_ne!(c.bgra(), original);
    draw(&mut c, 1200., 780., &q, None, &ui);
    assert_eq!(c.bgra(), original);
}

#[test]
fn narrow_scrolled_multilingual_rows_keep_controls_and_selection_separate() {
    let mut file = sample(DownloadState::Downloading);
    file.file_name = format!("{}-文件-العربية-資料.iso", "résumé".repeat(200));
    let q = project(&[file], 0, false);
    for scale in [1., 1.25, 1.5, 2.] {
        let mut c = Canvas::new((480. * scale) as u32, (440. * scale) as u32, scale);
        let mut ui = Ui::default();
        let l = draw(&mut c, 480., 440., &q, None, &ui);
        assert_eq!(
            cmd(&l, 440., 396.),
            Some(Command::Row("keep-id".into(), Action::Pause))
        );
        assert_eq!(c.fallbacks.len(), 1);
        assert!(c.fallbacks[0].rect[0] + c.fallbacks[0].rect[2] < 420.);
        ui.selected.push("keep-id".into());
        let selected = draw(&mut c, 480., 440., &q, None, &ui);
        assert!(cmd(&selected, 120., 395.).is_none());
        assert_eq!(cmd(&selected, 248., 393.), Some(Command::PauseSelected));
        ui.selected.clear();
        ui.scroll = 240.;
        let shifted = draw(&mut c, 480., 440., &q, None, &ui);
        assert!(shifted.edit.is_none());
        assert!(cmd(&shifted, 440., 396.).is_none());
        assert_eq!(
            cmd(&shifted, 440., 156.),
            Some(Command::Row("keep-id".into(), Action::Pause))
        );
    }
}

#[test]
fn completed_rows_never_offer_transfer_controls() {
    let mut done = sample(DownloadState::Completed);
    done.file_name = "я".repeat(512) + ".zip";
    let items = [done];
    let q = project(&items, 0, false);
    let opts = ReadyOptions::default();
    let history = ready(&items, 0, &opts);
    let mut c = Canvas::new(480, 440, 1.);
    for tab in [None, Some((&history, &opts))] {
        let l = draw(&mut c, 480., 440., &q, tab, &Ui::default());
        assert!(l
            .hits
            .iter()
            .any(|hit| hit.command == Command::Details("keep-id".into())));
        assert!(l
            .hits
            .iter()
            .any(|hit| hit.command == Command::Row("keep-id".into(), Action::Reveal)));
        assert!(!l.hits.iter().any(|hit| matches!(
            hit.command,
            Command::PauseAll | Command::ResumeAll | Command::SelectAll | Command::Select(_)
        )));
    }
}

#[test]
fn gradient_is_anchored_to_the_window_and_matches_the_header_across_scroll() {
    let q = project(&[sample(DownloadState::Downloading)], 0, false);
    let mut c = Canvas::new(800, 600, 1.);
    let mut ui = Ui {
        theme: "aurora".into(),
        ..Ui::default()
    };
    draw(&mut c, 800., 600., &q, None, &ui);
    // The top-left and bottom-right corners are the two extremes of a 150° gradient.
    assert_eq!(pixel(&c, 800, 0, 0), [0x2a, 0x2b, 0x0b, 255]);
    assert_eq!(pixel(&c, 800, 799, 599), [0x4d, 0x1f, 0x2a, 255]);
    assert_eq!(pixel(&c, 800, 400, 300)[3], 255);
    let header = pixel(&c, 800, 400, 70);
    let edge = pixel(&c, 800, 0, 450);
    ui.scroll = 154.;
    draw(&mut c, 800., 600., &q, None, &ui);
    assert_eq!(header, pixel(&c, 800, 400, 70));
    assert_eq!(edge, pixel(&c, 800, 0, 450));
    ui.theme = "sorbet".into();
    draw(&mut c, 800., 600., &q, None, &ui);
    assert_eq!(pixel(&c, 800, 0, 0), [0xc7, 0xd9, 0xff, 255]);
    c.resize(1024, 640, 1.);
    draw(&mut c, 1024., 640., &q, None, &ui);
    assert_eq!(pixel(&c, 1024, 1023, 639), [0xff, 0xd2, 0xe9, 255]);
    ui.theme = "lime".into();
    draw(&mut c, 1024., 640., &q, None, &ui);
    assert_eq!(pixel(&c, 1024, 0, 0), [0xea, 0xf1, 0xf3, 255]);
}

#[test]
fn optional_update_respects_dismissal_and_keeps_the_queue_controls() {
    let mut c = Canvas::new(480, 440, 1.);
    let q = project(&[sample(DownloadState::Downloading)], 0, false);
    let mut ui = Ui::default();
    ui.offer_update(Some("0.1.1".into()), false);
    let layout = draw(&mut c, 480., 440., &q, None, &ui);
    for expected in [
        Command::Install("0.1.1".into()),
        Command::Later,
        Command::Settings,
        Command::PauseAll,
        Command::Ready,
    ] {
        let [x, y, w, h] = layout
            .hits
            .iter()
            .find(|hit| hit.command == expected)
            .unwrap()
            .rect;
        assert_eq!(cmd(&layout, x + w / 2., y + h / 2.), Some(expected));
    }
    ui.dismiss_update();
    ui.offer_update(Some("0.1.1".into()), false);
    assert!(ui.update.is_none());
    ui.offer_update(Some("0.1.2".into()), true);
    assert_eq!(ui.update, Some(("0.1.2".into(), true)));
}

#[test]
fn drag_box_selects_the_rows_it_touches() {
    use crate::layout::{marquee_hits, remember_rows, row_rects};
    let mut c = Canvas::new(1200, 780, 1.);
    let mut second = sample(DownloadState::Paused);
    second.id = "other-id".into();
    let q = project(&[sample(DownloadState::Downloading), second], 0, false);
    let ui = Ui {
        limit: 3,
        ..Ui::default()
    };
    let layout = draw(&mut c, 1200., 780., &q, None, &ui);
    let rows = row_rects(&layout, 0.);
    assert_eq!(rows.len(), 2, "{rows:?}");
    let first = rows.iter().find(|(id, _)| id == "keep-id").unwrap().1;
    let other = rows.iter().find(|(id, _)| id == "other-id").unwrap().1;
    assert_eq!(first[3], 72.);
    // From the margin above the first row down into the second: both, in list order.
    let from_margin = [
        first[0] - 20.,
        first[1] - 8.,
        60.,
        other[1] + 10. - (first[1] - 8.),
    ];
    assert_eq!(marquee_hits(&rows, from_margin), ["keep-id", "other-id"]);
    // Inside the first row only.
    assert_eq!(
        marquee_hits(&rows, [first[0] + 40., first[1] + 10., 30., 20.]),
        ["keep-id"]
    );
    // Beside the rows, never touching them.
    assert!(marquee_hits(&rows, [first[0] - 30., first[1], 20., 200.]).is_empty());
    // A row that scrolled away keeps its place in list coordinates.
    let mut seen = Vec::new();
    remember_rows(&mut seen, rows.clone());
    remember_rows(&mut seen, row_rects(&layout, 0.));
    assert_eq!(seen.len(), 2);
    let scrolled = row_rects(&layout, 100.);
    assert_eq!(scrolled[0].1[1], rows[0].1[1] + 100.);
}

#[test]
fn drag_box_skips_rows_that_cannot_be_selected() {
    use crate::layout::row_rects;
    let mut c = Canvas::new(1200, 780, 1.);
    let mut done = sample(DownloadState::Completed);
    done.id = "done-id".into();
    let q = project(&[sample(DownloadState::Downloading), done], 0, false);
    let ui = Ui {
        limit: 3,
        ..Ui::default()
    };
    let layout = draw(&mut c, 1200., 780., &q, None, &ui);
    let ids: Vec<_> = row_rects(&layout, 0.)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(ids, ["keep-id"]);
}

#[test]
fn drag_box_draws_anywhere_the_pointer_goes() {
    // The pointer is captured during a drag, so the box can reach past every edge.
    let q = project(&[sample(DownloadState::Downloading)], 0, false);
    for scale in [1., 1.25, 1.5, 2.] {
        let (w, h) = (900., 640.);
        let mut c = Canvas::new((w * scale) as u32, (h * scale) as u32, scale);
        for rect in [
            [-500., -500., 2000., 2000.],
            [-80.5, 300.25, 40.75, 900.],
            [880.3, 60., 400., 10.],
            [450., 639.9, 0.4, 0.2],
            [10., 100., 0., 0.],
            [w - 1., h - 1., 1., 1.],
            [-1e6, -1e6, 2e6, 2e6],
        ] {
            let ui = Ui {
                limit: 3,
                marquee: Some(rect),
                selected: vec!["keep-id".into()],
                ..Ui::default()
            };
            draw(&mut c, w, h, &q, None, &ui);
        }
    }
}

#[test]
fn drag_box_is_drawn_over_the_rows() {
    let mut c = Canvas::new(1200, 780, 1.);
    let q = project(&[sample(DownloadState::Downloading)], 0, false);
    let plain = Ui {
        limit: 3,
        ..Ui::default()
    };
    draw(&mut c, 1200., 780., &q, None, &plain);
    let before = pixel(&c, 1200, 600, 600);
    let boxed = Ui {
        limit: 3,
        marquee: Some([500., 500., 200., 200.]),
        ..Ui::default()
    };
    draw(&mut c, 1200., 780., &q, None, &boxed);
    assert_ne!(pixel(&c, 1200, 600, 600), before);
    // Nothing is drawn above the top bar.
    let mut top = Ui {
        limit: 3,
        ..Ui::default()
    };
    draw(&mut c, 1200., 780., &q, None, &top);
    let bar = pixel(&c, 1200, 600, 20);
    top.marquee = Some([500., 0., 200., 300.]);
    draw(&mut c, 1200., 780., &q, None, &top);
    assert_eq!(pixel(&c, 1200, 600, 20), bar);
}

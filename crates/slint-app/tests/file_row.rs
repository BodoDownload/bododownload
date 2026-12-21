//! Exercise the same completed file row on both tabs and form factors.
use bododownload_slint::{ActionId, App, Flow, Session, Transfer, TransferGroup, TransferStatus};
use i_slint_backend_testing::{mock_elapsed_time, TestingBackend, TestingBackendOptions};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, LogicalSize, Model, Rgba8Pixel};
use std::{cell::RefCell, rc::Rc, time::Duration};

#[path = "support/cursor.rs"]
mod cursor;

fn file_app() -> App {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        renderer_name: Some("software".into()),
        mock_time: true,
        // Keep the mock clock and renderer local to each test thread.
        threading: false,
        ..Default::default()
    })))
    .unwrap();
    let app = App::new().unwrap();
    let s = app.global::<Session>();
    s.set_sample(true);
    s.set_complete(1);
    s.set_list_height(80.);
    s.set_phone_height(80.);
    s.set_rows(
        [Transfer {
            id: "one".into(),
            state: "Completed".into(),
            status: TransferStatus::Completed,
            primary: ActionId::Open,
            title: "Guide".into(),
            tail: ".pdf".into(),
            group: TransferGroup::Recent,
            ..Default::default()
        }]
        .as_slice()
        .into(),
    );
    app
}

#[test]
fn completed_rows_follow_platform_input_on_both_tabs() {
    let app = file_app();
    let s = app.global::<Session>();
    let actions = Rc::new(RefCell::new(Vec::new()));
    let log = actions.clone();
    let weak = app.as_weak();
    s.on_act(move |cmd, id| {
        assert_eq!(id, "one");
        if cmd == ActionId::FocusFile {
            let app = weak.unwrap();
            app.global::<Session>().set_focused_file(id);
            app.invoke_focus_queue();
        }
        log.borrow_mut().push(cmd);
    });
    app.show().unwrap();
    let frame = |ms| {
        mock_elapsed_time(Duration::from_millis(ms));
        app.window().take_snapshot().unwrap();
    };
    let tap = |position| {
        let button = PointerEventButton::Left;
        app.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        app.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        mock_elapsed_time(Duration::from_millis(30));
        app.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        frame(60);
    };
    let click = || {
        tap(LogicalPosition::new(
            s.get_row_left() + 125.,
            s.get_row_origin() + 31.,
        ))
    };
    for ready in [false, true] {
        s.set_ready(ready);
        for width in [1200., 390., 320.] {
            app.window().set_size(LogicalSize::new(width, 780.));
            s.set_mobile_storage(false);
            s.set_focused_file("".into());
            frame(1000);
            frame(1000);
            click();
            assert_eq!(
                actions.take(),
                [ActionId::FocusFile],
                "ready={ready}, width={width}"
            );
            click();
            assert_eq!(actions.take(), [ActionId::FocusFile, ActionId::Open]);
            app.window().dispatch_event(WindowEvent::KeyPressed {
                text: slint::platform::Key::Return.into(),
            });
            app.window().dispatch_event(WindowEvent::KeyReleased {
                text: slint::platform::Key::Return.into(),
            });
            assert_eq!(actions.take(), [ActionId::Open]);
            s.set_mobile_storage(true);
            frame(1000);
            click();
            assert_eq!(actions.take(), [ActionId::Open]);
            s.set_chosen(1);
            frame(1000);
            click();
            assert_eq!(actions.take(), [ActionId::Toggle]);
            s.set_chosen(0);
            #[cfg(debug_assertions)]
            {
                use i_slint_backend_testing::ElementHandle;
                frame(1000);
                let control = |name: &str| {
                    ElementHandle::find_by_accessible_label(&app, name)
                        .find(|c| c.computed_opacity() > 0.)
                        .unwrap_or_else(|| panic!("missing {name}"))
                };
                let more = control("More actions");
                let folder = control(if ready {
                    "Show in folder"
                } else {
                    "Show in folder Guide.pdf"
                });
                let left = more.absolute_position();
                let right = folder.absolute_position();
                let target = if width < 840. { 44. } else { 36. };
                assert_eq!(more.size(), folder.size());
                assert!(more.size().width >= target && more.size().height >= target);
                assert!((left.y - right.y).abs() < 0.5);
                let gap = right.x - left.x - more.size().width;
                assert!(gap >= 8., "ready={ready} width={width} gap={gap}");
                assert!(right.x + folder.size().width <= s.get_row_right());
                let y = left.y + more.size().height / 2.;
                tap(LogicalPosition::new(right.x - gap / 2., y));
                assert!(actions.take().is_empty(), "gap triggered an action");
                tap(LogicalPosition::new(left.x + more.size().width / 2., y));
                assert_eq!(actions.take(), [ActionId::Menu]);
                assert_eq!(s.get_menu_x(), left.x);
                assert_eq!(s.get_menu_anchor_width(), more.size().width);
                tap(LogicalPosition::new(right.x + folder.size().width / 2., y));
                assert_eq!(actions.take(), [ActionId::Reveal]);
            }
        }
    }
}

#[test]
fn only_the_press_origin_decides_between_file_drag_and_selection() {
    use cursor::Cursor;
    let app = file_app();
    let s = app.global::<Session>();
    let window = app.window();
    let actions = Rc::new(RefCell::new(Vec::new()));
    let log = actions.clone();
    s.on_act(move |cmd, id| log.borrow_mut().push((cmd, id.to_string())));
    let button = PointerEventButton::Left;
    let hover = |position| window.dispatch_event(WindowEvent::PointerMoved { position });
    let press = |position| {
        hover(position);
        window.dispatch_event(WindowEvent::PointerPressed { position, button });
    };
    let release =
        |position| window.dispatch_event(WindowEvent::PointerReleased { position, button });
    let frame = || {
        mock_elapsed_time(Duration::from_millis(700));
        window.take_snapshot().unwrap();
    };
    app.show().unwrap();
    for ready in [false, true] {
        s.set_ready(ready);
        for width in [1200., 390.] {
            window.set_size(LogicalSize::new(width, 840.));
            s.set_mobile_storage(false);
            frame();
            frame();
            let x = s.get_row_left();
            let y = s.get_row_origin();
            let name = LogicalPosition::new(x + 128., y + 31.);
            let space = LogicalPosition::new(x / 2., y + 12.);
            if ready && width > 1000. {
                let header = LogicalPosition::new(name.x, y - 20.);
                hover(header);
                assert_eq!(cursor::current(window), Cursor::Pointer);
                press(header);
                release(header);
                assert_eq!(s.get_sort(), "Name");
                assert_eq!(actions.take(), [(ActionId::Filter, String::new())]);
            }
            for (start, chosen) in [
                (name, 0),
                (name, 1),
                (LogicalPosition::new(x + 32., y + 31.), 1),
            ] {
                s.set_chosen(chosen);
                frame();
                hover(start);
                assert_eq!(cursor::current(window), Cursor::Pointer);
                press(start);
                hover(LogicalPosition::new(start.x + 1., start.y - 1.));
                frame();
                assert!(!s.get_tracking() && actions.borrow().is_empty());
                hover(LogicalPosition::new(start.x, start.y + 23.));
                hover(space);
                hover(start);
                assert!(!s.get_dragging() && !s.get_tracking());
                assert_eq!(cursor::current(window), Cursor::Grabbing);
                assert_eq!(
                    s.get_file_drag_id(),
                    "one",
                    "ready={ready}, {width}, {start:?}"
                );
                release(start);
                assert_eq!(actions.take(), [(ActionId::DragFile, "one".to_owned())]);
                assert!(s.get_file_drag_id().is_empty());
            }
            // Padding inside a row is never list whitespace. This includes
            // the gutters around the checkbox and the action buttons.
            for gutter in [x + 5., s.get_row_right() - 2.] {
                let edge = LogicalPosition::new(gutter, name.y);
                press(edge);
                hover(name);
                assert!(!s.get_tracking());
                window.dispatch_event(WindowEvent::PointerExited);
                assert_eq!(actions.take(), [(ActionId::DragFile, "one".to_owned())]);
                assert!(s.get_file_drag_id().is_empty());
            }
            s.set_chosen(0);
            if !ready {
                let rows = s.get_rows();
                let file = rows.row_data(0).unwrap();
                rows.set_row_data(
                    0,
                    Transfer {
                        status: TransferStatus::Paused,
                        primary: ActionId::Resume,
                        ..file.clone()
                    },
                );
                frame();
                press(name);
                hover(space);
                hover(name);
                assert_eq!(cursor::current(window), Cursor::NotAllowed);
                release(name);
                assert!(s.get_file_drag_id().is_empty() && actions.borrow().is_empty());
                assert!(!s.get_tracking() && !s.get_dragging());
                rows.set_row_data(0, file);
            }
            frame();
            hover(space);
            assert_eq!(cursor::current(window), Cursor::Default);
            press(space);
            hover(name);
            hover(LogicalPosition::new(name.x + 10., name.y));
            assert!(s.get_tracking() && s.get_dragging());
            assert_eq!(cursor::current(window), Cursor::Crosshair);
            window.dispatch_event(WindowEvent::PointerExited);
            assert!(!s.get_tracking() && !s.get_dragging());
            assert!(actions.borrow().is_empty());
            s.set_mobile_storage(true);
            frame();
            press(name);
            hover(LogicalPosition::new(name.x, name.y + 15.));
            window.dispatch_event(WindowEvent::PointerExited);
            assert!(s.get_file_drag_id().is_empty() && actions.borrow().is_empty());
        }
    }
}

fn luminance(pixel: &Rgba8Pixel) -> f64 {
    let linear = |channel: u8| {
        let v = f64::from(channel) / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(pixel.r) + 0.7152 * linear(pixel.g) + 0.0722 * linear(pixel.b)
}

// Compare an isolated label with the same row without text. This samples
// the actual surface behind each glyph even on glass or gradient themes.
// Use the solid interiors of strokes rather than their antialiased edges.
fn text_contrast(blank: &[Rgba8Pixel], label: &[Rgba8Pixel]) -> f64 {
    blank
        .iter()
        .zip(label)
        .filter(|(bg, fg)| bg != fg)
        .map(|(bg, fg)| {
            let a = luminance(bg);
            let b = luminance(fg);
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        })
        .fold(1., f64::max)
}

#[test]
fn highlighted_file_text_meets_aa_in_every_theme() {
    let app = file_app();
    let flow = app.global::<Flow>();
    let s = app.global::<Session>();
    let rows = s.get_rows();
    let mut file = rows.row_data(0).unwrap();
    file.title = "".into();
    file.tail = "".into();
    app.show().unwrap();

    let render = |file: Transfer| {
        rows.set_row_data(0, file);
        mock_elapsed_time(Duration::ZERO);
        let frame = app.window().take_snapshot().unwrap();
        let start = s.get_row_origin().round() as usize;
        let height = s.get_list_height() as usize;
        frame
            .as_slice()
            .chunks_exact(frame.width() as usize)
            .skip(start)
            .take(height)
            .flat_map(|line| &line[s.get_row_left() as usize..s.get_row_right() as usize])
            .copied()
            .collect::<Vec<_>>()
    };

    for (width, phone) in [(390., true), (1000., false)] {
        app.window().set_size(LogicalSize::new(width, 690.));
        s.set_mobile_storage(phone);
        for ready in [false, true] {
            s.set_ready(ready);
            for (index, theme) in flow.get_themes().iter().enumerate() {
                flow.set_choice(index as i32);
                flow.set_appearance(if theme.dark { "dark" } else { "light" }.into());
                s.set_focused_file("".into());
                s.set_chosen(0);
                rows.set_row_data(0, file.clone());
                // Settle the previous completion pulse and theme animation.
                for ms in [0, 50, 1000] {
                    mock_elapsed_time(Duration::from_millis(ms));
                }
                let plain = render(file.clone());
                assert_eq!(flow.get_theme().key, theme.key);
                assert_eq!(flow.get_t().ink, theme.colors.ink);
                assert_eq!(flow.get_phone(), phone);

                for (selected, landed) in [(false, false), (true, false), (false, true)] {
                    if landed && ready {
                        continue;
                    }
                    s.set_chosen(i32::from(selected));
                    s.set_focused_file(if landed || selected {
                        "".into()
                    } else {
                        file.id.clone()
                    });
                    let row = Transfer {
                        selected,
                        landed,
                        ..file.clone()
                    };
                    let case = format!(
                        "{} width={width} ready={ready} selected={selected} landed={landed}",
                        theme.key
                    );
                    let blank = render(row.clone());
                    let tinted = plain.iter().zip(&blank).filter(|(a, b)| a != b).count();
                    assert!(tinted > plain.len() / 4, "missing highlight in {case}");

                    for (label, title, category, size) in [
                        ("filename", "Guide.pdf", "", ""),
                        ("category", "", "Documents", ""),
                        ("size", "", "", "657 MB"),
                    ] {
                        let glyphs = render(Transfer {
                            title: title.into(),
                            category: category.into(),
                            size: size.into(),
                            ..row.clone()
                        });
                        let ratio = text_contrast(&blank, &glyphs);
                        assert!(ratio >= 4.5, "{label} in {case} has {ratio:.3}:1 contrast");
                    }
                }
            }
        }
    }
    app.hide().unwrap();
}

#[cfg(debug_assertions)]
mod support;

#[cfg(debug_assertions)]
#[test]
fn selection_swaps_faces_in_place_and_tracks_drag_immediately() {
    use i_slint_backend_testing::ElementHandle;
    let app = file_app();
    let s = app.global::<Session>();
    let flow = app.global::<Flow>();
    flow.set_appearance("dark".into());
    let half = flow.get_press() as u64 / 2;
    let rows = s.get_rows();
    let file = rows.row_data(0).unwrap();
    let select = |selected: bool| {
        s.set_chosen(i32::from(selected));
        rows.set_row_data(
            0,
            Transfer {
                selected,
                ..file.clone()
            },
        );
    };
    app.show().unwrap();
    for (width, ready) in [(1000., false), (390., false), (1000., true), (390., true)] {
        s.set_ready(ready);
        app.window().set_size(LogicalSize::new(width, 760.));
        let frame = |ms| {
            mock_elapsed_time(Duration::from_millis(ms));
            app.window().take_snapshot().unwrap()
        };
        for ms in [0, 50, 1500] {
            frame(ms);
        }
        let tile = |label| {
            ElementHandle::find_by_accessible_label(&app, label)
                .find(|it| it.computed_opacity() > 0.)
                .unwrap()
        };
        let target = tile("Select Guide.pdf");
        let origin = target.absolute_position();
        let size = target.size();
        // Keep the rounded corners and row tint out of the comparison.
        let sample = |ms, label| {
            let pixels = frame(ms);
            let current = tile(label);
            assert_eq!(current.absolute_position(), origin);
            assert_eq!(current.size(), size);
            support::glyph(&pixels, &current)
        };
        let off = "Select Guide.pdf";
        let on = "Deselect Guide.pdf";
        let icon = sample(0, off);
        select(true);
        assert!(sample(0, on) == icon, "file changed before the fade began");
        let midpoint = sample(half, on);
        // No ghost icon, file badge or check at the handoff.
        assert!(midpoint.iter().all(|p| *p == midpoint[0]));
        let check = sample(half, on);
        let accent = flow.get_t().accent;
        assert!(check
            .iter()
            .any(|p| (p.r, p.g, p.b) == (accent.red(), accent.green(), accent.blue())));
        select(false);
        assert!(
            sample(0, off) == check,
            "outgoing mark changed to an empty box"
        );
        assert!(sample(half * 2, off) == icon, "file did not return");
        s.set_dragging(true);
        select(true);
        assert!(sample(0, on) == check, "drag selection lagged");
        select(false);
        assert!(sample(0, off) == icon, "drag deselection lagged");
        s.set_dragging(false);
    }
    app.hide().unwrap();
}

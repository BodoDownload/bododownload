//! Exercise Slint's native click counting, including on tablet-width windows.
use bododownload_slint::{ActionId, App, Session, Transfer, TransferGroup, TransferStatus};
use i_slint_backend_testing::{mock_elapsed_time, TestingBackend, TestingBackendOptions};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, LogicalSize};
use std::{cell::RefCell, rc::Rc, time::Duration};

#[test]
fn completed_rows_follow_platform_input_on_both_tabs() {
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

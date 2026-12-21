//! Exercise real Slint scroll coordinates and both lists with a large model.
use bododownload_slint::{
    create_app, ActionId, ProgressSegment, Session, Transfer, TransferGroup, TransferStatus,
};
use i_slint_backend_testing::{mock_elapsed_time, TestingBackend, TestingBackendOptions};
use slint::{
    platform::WindowEvent, ComponentHandle, LogicalPosition, LogicalSize, Model, VecModel,
};
use std::time::Duration;

#[test]
fn large_lists_preserve_scroll_extent_and_mount_the_right_files() {
    const COUNT: usize = 10_000;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        renderer_name: Some("software".into()),
        mock_time: true,
        threading: true,
        ..Default::default()
    })))
    .unwrap();
    let root = tempfile::tempdir().unwrap();
    let app = create_app(root.path().join("state"), root.path().join("files")).unwrap();
    let s = app.global::<Session>();
    let model = s.get_rows();
    let rows = model.as_any().downcast_ref::<VecModel<Transfer>>().unwrap();
    s.set_sample(true);
    s.set_quiet(true);
    s.set_total(COUNT as i32);
    s.set_list_height(COUNT as f32 * 80.);
    s.set_phone_height(COUNT as f32 * 74.);
    app.show().unwrap();
    let frame = || {
        mock_elapsed_time(Duration::from_millis(100));
        app.window().take_snapshot().unwrap();
    };
    for ready in [false, true] {
        s.set_ready(ready);
        s.set_complete(if ready { COUNT as i32 } else { 0 });
        if !ready {
            let bars = (0..COUNT)
                .map(|i| ProgressSegment {
                    id: i.to_string().into(),
                    weight: 8.,
                    fraction: 0.5,
                    ..Default::default()
                })
                .collect::<VecModel<_>>();
            s.set_bars(std::rc::Rc::new(bars).into());
        } else {
            s.set_bars(Default::default());
        }
        rows.set_vec(
            (0..COUNT)
                .map(|i| Transfer {
                    id: format!("file-{i}").into(),
                    title: format!("download-{i}").into(),
                    tail: ".txt".into(),
                    state: if ready { "Completed" } else { "Paused" }.into(),
                    status: if ready {
                        TransferStatus::Completed
                    } else {
                        TransferStatus::Paused
                    },
                    primary: if ready {
                        ActionId::Open
                    } else {
                        ActionId::Resume
                    },
                    group: if ready {
                        TransferGroup::Recent
                    } else {
                        TransferGroup::Paused
                    },
                    top: i as f32 * if ready { 64. } else { 80. },
                    phone_top: i as f32 * if ready { 64. } else { 74. },
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        );
        app.invoke_reindex_rows(true);
        for width in [1200., 390.] {
            app.window().set_size(LogicalSize::new(width, 800.));
            frame();
            frame();
            frame();
            if !ready && width == 390. {
                assert_eq!(s.get_bars().row_count(), COUNT);
                assert!(s.get_meter_bars().row_count() < 130);
            }
            let top = app.get_viewport_top();
            app.window().dispatch_event(WindowEvent::PointerScrolled {
                position: LogicalPosition::new(width / 2., 560.),
                delta_x: 0.,
                delta_y: -8000.,
            });
            frame();
            frame();
            frame();
            let offset = app.get_viewport_top();
            assert!(
                offset > top + 1000.,
                "scroll failed {width} ready={ready}: {top} => {offset}"
            );
            let step = if ready {
                64.
            } else if width == 390. {
                74.
            } else {
                80.
            };
            let first = (offset / step).floor() as usize;
            let last = ((offset + 799.) / step).floor() as usize;
            let mounted = app.get_viewport_rows();
            assert!(mounted.row_count() <= 23);
            assert_eq!(s.get_rows().row_count(), COUNT);
            for i in first..=last {
                assert!(
                    mounted.iter().any(|row| row.id == format!("file-{i}")),
                    "missing {i} in {width} ready={ready}"
                );
            }
            assert!(!mounted.iter().any(|row| row.id == "file-0"));
        }
    }
    app.hide().unwrap();
}

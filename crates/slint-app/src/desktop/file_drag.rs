//! A native, copy-only file drag starts after Slint has returned from the
//! pointer callback. Never hold a queue borrow across a native drag loop.
use crate::{ActionId, App, Session, Transfer};
use bododownload_engine::Engine;
use slint::{ComponentHandle, Model};
use std::{path::PathBuf, rc::Rc};

#[cfg(target_os = "linux")]
mod linux;

type Start = Rc<dyn Fn(&App, Transfer, Vec<PathBuf>) -> Result<(), String>>;

pub(crate) struct Source {
    start: Start,
    pending: Option<slint::JoinHandle<()>>,
}

impl Source {
    pub(crate) fn new(app: &App) -> Self {
        Self {
            start: attach(app),
            pending: None,
        }
    }

    pub(crate) fn begin(
        &mut self,
        app: &App,
        engine: Engine,
        id: &str,
        ids: Vec<String>,
    ) -> Result<(), slint::EventLoopError> {
        if let Some(previous) = self.pending.take() {
            previous.abort();
        }
        let weak = app.as_weak();
        let source = id.to_owned();
        let start = self.start.clone();
        self.pending = Some(slint::spawn_local(async move {
            // Check publication identity, including for files on a slow external volume.
            let files = tokio::task::spawn_blocking(move || {
                let files = ids
                    .iter()
                    .map(|id| engine.completed_file(id))
                    .collect::<Result<Vec<_>, _>>();
                (ids, files)
            })
            .await;
            let Some(app) = weak.upgrade() else { return };
            let session = app.global::<Session>();
            if session.get_file_drag_id() != source {
                return;
            }
            // The OS may consume the release. Cancel Slint's pointer grab first
            // so a later move cannot cause a click or a second drag.
            session.set_file_drag_id(Default::default());
            app.window()
                .dispatch_event(slint::platform::WindowEvent::PointerExited);
            if !app.window().is_visible() || session.get_opened() {
                return;
            }
            let result = match files {
                Ok((ids, Ok(paths))) => {
                    let Some(row) = live_source(&session, &source, &ids) else {
                        return;
                    };
                    start(&app, row, paths)
                }
                _ => Err("A file was moved, changed or deleted.".into()),
            };
            if let Err(message) = result {
                session.invoke_act(ActionId::Notify, message.into());
            }
        })?);
        Ok(())
    }
}

// Filtering, selection or removal can change while the disk is busy.
// Never hand off files the user can no longer see in the selection.
fn live_source(s: &Session, source: &str, ids: &[String]) -> Option<Transfer> {
    let mut remaining: std::collections::HashSet<_> = ids.iter().map(String::as_str).collect();
    let mut origin = None;
    for row in s.get_rows().iter() {
        if !remaining.remove(row.id.as_str()) {
            continue;
        }
        if !crate::queue::actions::accepts(ActionId::DragFile, row.primary)
            || (ids.len() > 1 && !row.selected)
        {
            return None;
        }
        if row.id == source {
            origin = Some(row);
        }
        if remaining.is_empty() {
            return origin;
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn pressed() -> bool {
    objc2_app_kit::NSEvent::pressedMouseButtons() & 1 != 0
}

#[cfg(windows)]
fn pressed() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};
    // SAFETY: query the physical button mapped to a logical primary click.
    unsafe {
        let key = if GetSystemMetrics(SM_SWAPBUTTON) == 0 {
            VK_LBUTTON
        } else {
            VK_RBUTTON
        };
        GetAsyncKeyState(i32::from(key)) < 0
    }
}

#[cfg(any(target_os = "macos", windows))]
fn attach(_: &App) -> Start {
    use slint::winit_030::WinitWindowAccessor;
    Rc::new(|app, row, paths| {
        let icon = preview(&app.global::<Session>(), row)?;
        if !pressed() || app.window().with_winit_window(|w| w.has_focus()) != Some(true) {
            return Ok(());
        }
        drag::start_drag(
            &app.window().window_handle(),
            drag::DragItem::Files(paths),
            drag::Image::Raw(icon),
            |_, _| {},
            drag::Options {
                mode: drag::DragMode::Copy,
                ..Default::default()
            },
        )
        .map_err(|error| format!("Could not drag files. {error}"))
    })
}

// Reuse the file tile's cached application artwork or its file-type glyph.
// No synchronous OS icon lookup or temporary files on pointer movement.
#[cfg(any(target_os = "macos", windows))]
fn preview(s: &Session, row: Transfer) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let fallback = s.invoke_kind_icon(row.kind.clone());
    let pixels = s
        .invoke_artwork(row)
        .row_data(0)
        .and_then(|icon| icon.to_rgba8())
        .or_else(|| fallback.to_rgba8())
        .ok_or("Could not load the file icon.")?;
    let mut data = Vec::new();
    image::codecs::png::PngEncoder::new(&mut data)
        .write_image(
            pixels.as_bytes(),
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|error| error.to_string())?;
    Ok(data)
}

#[cfg(target_os = "linux")]
fn attach(app: &App) -> Start {
    use slint::winit_030::{EventResult, WinitWindowAccessor};
    use std::cell::RefCell;
    let state = Rc::new(RefCell::new(None));
    let current = state.clone();
    let weak = app.as_weak();
    let mut attached = None;
    // A tray/offer launch can defer creation of the main window. Attach
    // before the first press and renew the source if winit recreates it.
    app.window().on_winit_window_event(move |window, _| {
        let id = window.with_winit_window(|window| window.id());
        if id != attached {
            attached = id;
            let weak = weak.clone();
            current.replace(Some(linux::attach(window, move |error| {
                let _ = weak.upgrade_in_event_loop(move |app| {
                    app.global::<Session>()
                        .invoke_act(ActionId::Notify, error.into());
                });
            })));
        }
        EventResult::Propagate
    });
    Rc::new(move |_, _, paths| {
        let source = state.borrow();
        let start = source.as_ref().ok_or("File drag unavailable.")?;
        start(&paths)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_live_files_can_be_handed_off_after_a_slow_lookup() {
        i_slint_backend_testing::init_no_event_loop();
        let app = App::new().unwrap();
        let s = app.global::<Session>();
        let file = |id: &str, selected| Transfer {
            id: id.into(),
            kind: "Document".into(),
            selected,
            primary: ActionId::Open,
            status: crate::TransferStatus::Completed,
            ..Default::default()
        };
        let ids = ["a".into(), "b".into()];
        let a = file("a", true);
        s.set_rows([a.clone(), file("b", true)].as_slice().into());
        assert!(live_source(&s, "a", &ids).is_some());
        s.set_rows([a.clone(), file("b", false)].as_slice().into());
        assert!(live_source(&s, "a", &ids).is_none());
        s.set_rows([a.clone()].as_slice().into());
        assert!(live_source(&s, "a", &ids).is_none());
        assert!(live_source(&s, "a", &ids[..1]).is_some());
        #[cfg(any(windows, target_os = "macos"))]
        {
            let png = preview(&s, a).expect("file-type fallback before app artwork is ready");
            let decoded = image::load_from_memory(&png).unwrap().to_rgba8();
            assert!(decoded.pixels().any(|p| p[3] != 0));
        }
    }
}

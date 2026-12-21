//! File artwork is transient. Only the worker opens files or asks the OS for icons.
//! Each tile observes a one-image model, so finishing a lookup doesn't rebuild
//! the queue, restart its animations, or require a timer when downloads are idle.
mod embedded;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use crate::{App, Session, Transfer, TransferStatus};
use image::{imageops, RgbaImage};
use slint::{ComponentHandle, Image, SharedPixelBuffer, VecModel};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc,
};
use tokio::sync::oneshot;

pub(crate) const EDGE: u32 = 96;
const CAPACITY: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Source {
    Handler(String),
    Installer { id: String, path: PathBuf },
}

impl Source {
    fn for_item(item: &Transfer) -> Option<Self> {
        match item.extension.as_str() {
            "" => None,
            "EXE" | "APK" => {
                if item.status != TransferStatus::Completed {
                    return None;
                }
                let name = format!("{}{}", item.title, item.tail);
                if Path::new(&name).file_name()? != name.as_str() {
                    return None;
                }
                Some(Self::Installer {
                    id: item.id.to_string(),
                    path: Path::new(item.folder.as_str()).join(name),
                })
            }
            _ => Some(Self::Handler(item.extension.to_ascii_lowercase())),
        }
    }
}

type Request = (Source, oneshot::Sender<Option<RgbaImage>>);

pub(crate) fn connect(app: &App, _engine: &bododownload_engine::Engine) {
    let (send, requests) = mpsc::sync_channel::<Request>(CAPACITY);
    #[cfg(target_os = "android")]
    let handler = crate::android::icon_resolver();
    #[cfg(target_os = "android")]
    let engine = _engine.clone();
    #[cfg(target_os = "macos")]
    let handler = macos::handler;
    #[cfg(windows)]
    let handler = windows::handler;
    #[cfg(target_os = "linux")]
    let handler = linux::handler;
    #[cfg(not(any(
        target_os = "macos",
        windows,
        target_os = "linux",
        target_os = "android"
    )))]
    let handler = |_: &str| None;

    let worker = std::thread::Builder::new()
        .name("file-icons".into())
        .spawn(move || {
            for (source, result) in requests {
                if result.is_closed() {
                    continue;
                }
                let icon = match source {
                    Source::Installer { path, id: _id } => {
                        #[cfg(target_os = "android")]
                        let file = engine.open_completed(&_id).ok();
                        std::panic::catch_unwind(|| {
                            #[cfg(target_os = "android")]
                            return embedded::read_file(file?, &path);
                            #[cfg(not(target_os = "android"))]
                            embedded::read(&path)
                        })
                        .ok()
                        .flatten()
                    }
                    Source::Handler(ext) => handler(&ext),
                };
                let _ = result.send(icon.and_then(thumbnail));
            }
        });
    if worker.is_err() {
        return;
    }
    let cache = RefCell::new(HashMap::<Source, Rc<VecModel<Image>>>::new());
    app.global::<Session>().on_artwork(move |item| {
        let Some(source) = Source::for_item(&item) else {
            return Default::default();
        };
        let mut cache = cache.borrow_mut();
        if let Some(model) = cache.get(&source) {
            return model.clone().into();
        }
        // Keep models currently attached to tiles. A very large collection can
        // still use the built-in glyphs without unbounded texture allocations.
        if cache.len() >= CAPACITY {
            cache.retain(|_, model| Rc::strong_count(model) > 1);
            if cache.len() >= CAPACITY {
                return Default::default();
            }
        }
        let (reply, pixels) = oneshot::channel();
        if send.try_send((source.clone(), reply)).is_err() {
            return Default::default();
        }
        let model = Rc::new(VecModel::default());
        cache.insert(source, model.clone());
        let target = Rc::downgrade(&model);
        let _ = slint::spawn_local(async move {
            if let (Ok(Some(icon)), Some(model)) = (pixels.await, target.upgrade()) {
                let buffer =
                    SharedPixelBuffer::clone_from_slice(icon.as_raw(), icon.width(), icon.height());
                model.push(Image::from_rgba8(buffer));
            }
        });
        model.into()
    });
}

// Trim launcher padding proportionally. Don't assume any particular platform's
// safe area or stretch non-square icons.
fn thumbnail(mut image: RgbaImage) -> Option<RgbaImage> {
    let (mut left, mut top) = image.dimensions();
    let (mut right, mut bottom) = (0, 0);
    for (x, y, pixel) in image.enumerate_pixels() {
        if pixel[3] > 16 {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    if left >= right || top >= bottom {
        return None;
    }
    let crop = imageops::crop(&mut image, left, top, right - left, bottom - top).to_image();
    Some(
        image::DynamicImage::from(crop)
            .thumbnail(EDGE, EDGE)
            .into_rgba8(),
    )
}

#[cfg(any(windows, target_os = "macos"))]
fn straight_alpha(mut pixels: RgbaImage) -> RgbaImage {
    for p in pixels.pixels_mut() {
        let a = u16::from(p[3]);
        if a != 0 && a != 255 {
            for c in &mut p.0[..3] {
                *c = (u16::from(*c) * 255 / a).min(255) as u8;
            }
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_finished_installers_use_their_own_file() {
        let mut item = Transfer {
            title: "setup".into(),
            tail: ".EXE".into(),
            extension: "EXE".into(),
            id: "first".into(),
            status: TransferStatus::Downloading,
            ..Default::default()
        };
        assert_eq!(Source::for_item(&item), None);
        item.status = TransferStatus::Completed;
        let first = Source::for_item(&item).unwrap();
        assert!(
            matches!(first, Source::Installer { ref path, .. } if path == Path::new("setup.EXE"))
        );
        item.id = "second".into();
        assert_ne!(Source::for_item(&item).unwrap(), first);
        item.title = "../setup".into();
        assert_eq!(Source::for_item(&item), None);
        item.extension = "PDF".into();
        assert_eq!(Source::for_item(&item), Some(Source::Handler("pdf".into())));
    }

    #[test]
    fn thumbnail_trims_padding_without_distorting_artwork() {
        let mut bitmap = RgbaImage::new(256, 256);
        assert!(thumbnail(bitmap.clone()).is_none());
        for y in 80..160 {
            for x in 40..200 {
                bitmap.put_pixel(x, y, image::Rgba([100, 20, 120, 255]));
            }
        }
        assert_eq!(thumbnail(bitmap).unwrap().dimensions(), (EDGE, EDGE / 2));
    }

    #[test]
    fn unavailable_or_invalid_installers_leave_the_category_icon() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["setup.exe", "demo.apk"] {
            let path = dir.path().join(file);
            assert!(embedded::read(&path).is_none());
            std::fs::write(&path, b"not an installer").unwrap();
            assert!(embedded::read(&path).is_none());
        }
    }
}

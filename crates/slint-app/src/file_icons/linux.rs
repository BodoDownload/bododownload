use gdk_pixbuf::Pixbuf;
use gio::prelude::*;
use image::RgbaImage;

pub(super) fn handler(ext: &str) -> Option<RgbaImage> {
    let (mime, uncertain) = gio::content_type_guess(Some(format!("file.{ext}")), None);
    if uncertain {
        return None;
    }
    let icon = gio::AppInfo::default_for_type(&mime, false)?.icon()?;
    let edge = super::EDGE;
    let path = if let Some(file) = icon.downcast_ref::<gio::FileIcon>() {
        file.file().path()?
    } else {
        let themed = icon.downcast_ref::<gio::ThemedIcon>()?;
        themed.names().iter().find_map(|name| {
            freedesktop_icons::lookup(name)
                .with_size(edge as u16)
                .find()
        })?
    };
    let bitmap = Pixbuf::from_file_at_scale(path, edge as i32, edge as i32, true).ok()?;
    let rgba = bitmap.add_alpha(false, 0, 0, 0).ok()?;
    let width = rgba.width() as u32;
    let height = rgba.height() as u32;
    let bytes = rgba.read_pixel_bytes();
    let mut pixels = Vec::new();
    for row in bytes.chunks(rgba.rowstride() as usize) {
        pixels.extend_from_slice(row.get(..width as usize * 4)?);
    }
    RgbaImage::from_raw(width, height, pixels)
}

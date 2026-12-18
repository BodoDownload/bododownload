use image::RgbaImage;
use std::ffi::{c_char, CString};

extern "C" {
    fn bodo_handler_icon(extension: *const c_char, rgba: *mut u8, edge: i32) -> bool;
}

pub(super) fn handler(extension: &str) -> Option<RgbaImage> {
    let ext = CString::new(extension).ok()?;
    let edge = super::EDGE;
    let mut pixels = RgbaImage::new(edge, edge);
    // The bridge fills exactly edge * edge premultiplied RGBA pixels.
    if !unsafe { bodo_handler_icon(ext.as_ptr(), pixels.as_mut_ptr(), edge as i32) } {
        return None;
    }
    Some(super::straight_alpha(pixels))
}

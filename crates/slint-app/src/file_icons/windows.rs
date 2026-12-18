use image::RgbaImage;
use std::{mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Graphics::Gdi::*,
    Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
    System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
    UI::{Shell::*, WindowsAndMessaging::*},
};

// Ask Explorer for the registered file type icon. Never send it a downloaded
// path, which could invoke a thumbnail provider on untrusted file contents.
pub(super) fn handler(ext: &str) -> Option<RgbaImage> {
    let name: Vec<u16> = format!("file.{ext}").encode_utf16().chain([0]).collect();
    let mut info = SHFILEINFOW::default();
    unsafe {
        if CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return None;
        }
        let found = SHGetFileInfoW(
            name.as_ptr(),
            FILE_ATTRIBUTE_NORMAL,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
        );
        let result = if found != 0 && !info.hIcon.is_null() {
            let pixels = render(info.hIcon);
            DestroyIcon(info.hIcon);
            pixels
        } else {
            None
        };
        CoUninitialize();
        result
    }
}

unsafe fn render(icon: HICON) -> Option<RgbaImage> {
    let edge = GetSystemMetrics(SM_CXICON).clamp(16, super::EDGE as i32);
    let dc = CreateCompatibleDC(null_mut());
    if dc.is_null() {
        return None;
    }
    let mut info = BITMAPINFO::default();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = edge;
    info.bmiHeader.biHeight = -edge;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    let mut bits = null_mut();
    let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    let mut image = None;
    if !bitmap.is_null() {
        let old = SelectObject(dc, bitmap);
        if !old.is_null() {
            let len = (edge * edge * 4) as usize;
            bits.write_bytes(0, len);
            if DrawIconEx(dc, 0, 0, icon, edge, edge, 0, null_mut(), DI_NORMAL) != 0 {
                GdiFlush();
                let bgra = std::slice::from_raw_parts(bits.cast::<u8>(), len);
                image = RgbaImage::from_raw(edge as u32, edge as u32, bgra.to_vec());
            }
            SelectObject(dc, old);
        }
        DeleteObject(bitmap);
    }
    DeleteDC(dc);
    let mut image = image?;
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(super::straight_alpha(image))
}

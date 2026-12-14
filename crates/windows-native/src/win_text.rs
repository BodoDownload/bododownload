//! Render whole runs requiring Windows font fallback after presenting the BGRA buffer.
use crate::draw_queue::Canvas;
use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};

/// # Safety
/// The caller owns a valid paint DC for this window for the entire call.
pub unsafe fn draw_fallbacks(dc: HDC, canvas: &Canvas, scale: f32) {
    if canvas.fallbacks.is_empty() {
        return;
    }
    let px = |v: f32| (v * scale).round() as i32;
    let family: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
    for run in &canvas.fallbacks {
        let [x, y, w, h] = run.rect;
        let mut rect = RECT {
            left: px(x),
            top: px(y),
            right: px(x + w),
            bottom: px(y + h),
        };
        let saved = unsafe { SaveDC(dc) };
        if saved == 0 {
            continue;
        }
        unsafe {
            let font = CreateFontW(
                -px(run.size),
                0,
                0,
                0,
                run.weight.into(),
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                OUT_DEFAULT_PRECIS.into(),
                CLIP_DEFAULT_PRECIS.into(),
                CLEARTYPE_QUALITY.into(),
                DEFAULT_PITCH.into(),
                family.as_ptr(),
            );
            if !font.is_null() {
                SelectObject(dc, font);
            }
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, run.ink.swap_bytes() >> 8);
            IntersectClipRect(
                dc,
                rect.left,
                rect.top.max(px(72.)),
                rect.right,
                rect.bottom,
            );
            for &[l, t, width, height] in canvas.exclusions.iter().take(run.exclude_count) {
                ExcludeClipRect(dc, px(l), px(t), px(l + width), px(t + height));
            }
            DrawTextW(
                dc,
                run.text.as_ptr(),
                run.text.len() as i32,
                &mut rect,
                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            RestoreDC(dc, saved);
            if !font.is_null() {
                DeleteObject(font);
            }
        }
    }
}

use super::*;

pub(super) const PAPER: u32 = 0xeaf1f3;
const LIME: u32 = 0x6df3c6;
const INK: u32 = 0x101111;
const GREY: u32 = 0x53565c;
const WHITE: u32 = 0xffffff;

pub(super) unsafe fn logo() -> HICON {
    // The existing app icon includes a full-resolution PNG in its ICO directory.
    let data = include_bytes!("../../../../src-tauri/icons/icon.ico");
    let count = u16::from_le_bytes([data[4], data[5]]) as usize;
    for entry in data[6..].as_chunks::<16>().0.iter().take(count) {
        if entry[0] == 0 {
            let size = u32::from_le_bytes(entry[8..12].try_into().unwrap());
            let start = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
            if let Some(img) = data.get(start..start + size as usize) {
                return CreateIconFromResourceEx(
                    img.as_ptr(),
                    size,
                    1,
                    0x30000,
                    96,
                    96,
                    LR_DEFAULTCOLOR,
                );
            }
        }
    }
    null_mut()
}

pub(super) unsafe fn font(dpi: u32, size: i32, weight: i32) -> HFONT {
    CreateFontW(
        -scale(dpi, size),
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET.into(),
        0,
        0,
        CLEARTYPE_QUALITY.into(),
        0,
        w!("Segoe UI"),
    )
}

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

struct Canvas {
    dc: HDC,
    dpi: u32,
}
impl Canvas {
    unsafe fn fill(&self, r: RECT, color: u32, radius: i32) {
        let brush = GetStockObject(DC_BRUSH);
        SetDCBrushColor(self.dc, color);
        if radius == 0 {
            FillRect(self.dc, &r, brush);
        } else {
            let old = SelectObject(self.dc, brush);
            let pen = SelectObject(self.dc, GetStockObject(NULL_PEN));
            let d = scale(self.dpi, 2 * radius);
            RoundRect(self.dc, r.left, r.top, r.right, r.bottom, d, d);
            SelectObject(self.dc, pen);
            SelectObject(self.dc, old);
        }
    }

    unsafe fn text(&self, text: &str, mut r: RECT, size: i32, color: u32, flags: u32) {
        let text = wide(text);
        let f = font(self.dpi, size, if size >= 15 { 600 } else { 400 });
        let old = SelectObject(self.dc, f);
        SetTextColor(self.dc, color);
        SetBkMode(self.dc, TRANSPARENT as i32);
        DrawTextW(
            self.dc,
            text.as_ptr(),
            -1,
            &mut r,
            flags | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        SelectObject(self.dc, old);
        DeleteObject(f);
    }
}

fn bytes(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.2} GiB", n as f64 / 1073741824.)
    } else if n >= 1 << 20 {
        format!("{:.1} MiB", n as f64 / 1048576.)
    } else if n >= 1024 {
        format!("{} KiB", n / 1024)
    } else {
        format!("{n} B")
    }
}

fn phase(d: &Download) -> &str {
    match d.state {
        State::Queued => "Up next",
        State::Preparing => "Connecting…",
        State::Downloading => "Downloading",
        State::Pausing => "Pausing…",
        State::Paused => "Paused",
        State::Finalizing => "Finishing…",
        State::Completed => "Completed",
        State::Canceled => "Canceled",
        State::Failed => "Needs attention",
    }
}

pub(super) unsafe fn item(info: &DRAWITEMSTRUCT, dpi: u32) {
    let c = Canvas { dc: info.hDC, dpi };
    let px = |n| scale(dpi, n);
    let mut r = info.rcItem;
    c.fill(r, if info.CtlID == ADD { WHITE } else { PAPER }, 0);
    let selected = info.itemState & ODS_SELECTED != 0;
    if info.CtlID == LIST {
        ITEMS.with_borrow(|items| {
            let Some(d) = items.get(info.itemID as usize) else {
                return;
            };
            r.bottom -= px(6);
            c.fill(r, if selected { INK } else { WHITE }, 16);
            let text = if selected { WHITE } else { INK };
            let left = r.left + px(17);
            let right = r.right - px(18);
            let t = r.top;
            c.text(
                &d.file_name,
                rect(left, t + px(7), right - px(145), t + px(33)),
                17,
                text,
                DT_LEFT,
            );
            let color = match d.state {
                State::Failed => 0x8384ee,
                State::Paused | State::Canceled => 0xb9b9b9,
                _ => LIME,
            };
            let fraction = if d.state == State::Completed {
                1.
            } else {
                d.bytes_written as f64 / d.total_bytes.unwrap_or(u64::MAX).max(1) as f64
            }
            .clamp(0., 1.);
            let status = if d.state == State::Downloading && d.total_bytes.is_some() {
                format!("{:.0}%", (fraction * 100.).floor())
            } else {
                phase(d).into()
            };
            c.text(
                &status,
                rect(right - px(142), t + px(7), right, t + px(33)),
                16,
                if selected { color } else { INK },
                DT_RIGHT,
            );
            let mut detail = bytes(d.bytes_written);
            if d.state == State::Downloading {
                if let Some(total) = d.total_bytes {
                    detail.push_str(&format!(" / {}", bytes(total)));
                }
                detail.push_str(&format!("    ·    {}/s", bytes(d.speed_bps)));
            } else if let Some(e) = &d.error {
                detail = e.clone();
            }
            c.text(
                &detail,
                rect(left, t + px(29), right, t + px(53)),
                14,
                if selected { PAPER } else { GREY },
                DT_LEFT,
            );
            let track = rect(left, t + px(56), right, t + px(61));
            c.fill(track, if selected { 0x414141 } else { 0xe2e5e6 }, 3);
            let length = ((right - left) as f64 * fraction) as i32;
            if length > 0 {
                c.fill(
                    RECT {
                        right: left + length,
                        ..track
                    },
                    color,
                    3,
                );
            }
        });
    } else {
        let (background, fg) = match info.CtlID {
            ADD => (LIME, INK),
            ACTION => (INK, WHITE),
            _ => (0xdfe4e6, INK),
        };
        if selected {
            InflateRect(&mut r, -px(2), -px(2));
        }
        c.fill(r, background, 22);
        let mut title = [0u16; 48];
        let n = GetWindowTextW(info.hwndItem, title.as_mut_ptr(), title.len() as i32);
        c.text(
            &String::from_utf16_lossy(&title[..n as usize]),
            r,
            16,
            fg,
            DT_CENTER,
        );
    }
    if info.itemState & ODS_FOCUS != 0 {
        InflateRect(&mut r, -px(9), -px(5));
        DrawFocusRect(info.hDC, &r);
    }
}

pub(super) unsafe fn window(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let dc = BeginPaint(hwnd, &mut ps);
    let dpi = GetDpiForWindow(hwnd);
    let c = Canvas { dc, dpi };
    let px = |n| scale(dpi, n);
    let mut r = RECT::default();
    GetClientRect(hwnd, &mut r);
    let w = r.right;
    c.fill(ps.rcPaint, PAPER, 0);
    let icon = GetClassLongPtrW(hwnd, GCLP_HICON) as HICON;
    DrawIconEx(
        dc,
        px(25),
        px(24),
        icon,
        px(60),
        px(60),
        0,
        null_mut(),
        DI_NORMAL,
    );
    c.text(
        "BodoDownload",
        rect(px(100), px(20), w - px(155), px(60)),
        26,
        INK,
        DT_LEFT,
    );
    c.text(
        "Ink-credibly fast.",
        rect(px(101), px(54), w - px(155), px(78)),
        14,
        GREY,
        DT_LEFT,
    );
    c.fill(rect(px(24), px(105), w - px(24), px(155)), WHITE, 25);
    ITEMS.with_borrow(|items| {
        let speed = items
            .iter()
            .filter(|d| d.state == State::Downloading)
            .map(|d| d.speed_bps)
            .sum();
        c.text(
            &format!("{}/s", bytes(speed)),
            rect(w - px(200), px(26), w - px(24), px(80)),
            21,
            INK,
            DT_RIGHT,
        );
        c.text(
            &format!("Downloads   {}", items.len()),
            rect(px(26), px(161), w - px(26), px(203)),
            16,
            INK,
            DT_LEFT,
        );
        c.text(
            if PENDING.get() {
                "Checking link…"
            } else {
                "Ctrl + L"
            },
            rect(w - px(140), px(161), w - px(28), px(203)),
            14,
            GREY,
            DT_RIGHT,
        );
        if items.is_empty() {
            let mid = (r.bottom + px(160)) / 2;
            c.text(
                if PENDING.get() {
                    "Checking your link…"
                } else {
                    "Your queue is empty"
                },
                rect(0, mid - px(36), w, mid),
                22,
                INK,
                DT_CENTER,
            );
            c.text(
                "Paste a link above to save a file to Downloads.",
                rect(0, mid, w, mid + px(30)),
                14,
                GREY,
                DT_CENTER,
            );
        }
    });
    EndPaint(hwnd, &ps);
}

//! One UI thread owns the HWNDs. The engine never receives a window handle.
//! Window callbacks can be reentrant, so they only read snapshots or post a
//! command. All changes to the snapshot happen in the outer message loop.
mod paint;

use crate::controller::Controller;
use bododownload_engine::{Download, DownloadState as State};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::{
    core::{w, GUID},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Com::*, LibraryLoader::GetModuleHandleW},
        UI::{Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};

const URL: u32 = 101;
const ADD: u32 = 102;
const LIST: u32 = 103;
const ACTION: u32 = 104;
const STOP: u32 = 105;
const COMMAND: u32 = WM_APP + 1;
const CLOSE: u32 = WM_APP + 2;
const CLOCK: usize = 1;
const TITLE: *const u16 = w!("BodoDownload");
const CLASS: *const u16 = w!("BodoDownloadNative");

thread_local! {
    static PENDING: Cell<bool> = const { Cell::new(false) };
    static ITEMS: RefCell<Vec<Download>> = const { RefCell::new(Vec::new()) };
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn scale(dpi: u32, n: i32) -> i32 {
    (n * dpi as i32 + 48) / 96
}

unsafe fn folder(id: &GUID) -> Result<PathBuf, String> {
    let mut path = null_mut();
    if SHGetKnownFolderPath(id, 0, null_mut(), &mut path) < 0 {
        return Err("Windows couldn’t locate your user folders.".into());
    }
    let mut len = 0;
    while *path.add(len) != 0 {
        len += 1;
    }
    let text = String::from_utf16(std::slice::from_raw_parts(path, len));
    CoTaskMemFree(path.cast());
    text.map(PathBuf::from)
        .map_err(|_| "Invalid folder name.".into())
}

unsafe fn alert(hwnd: HWND, text: &str) {
    MessageBoxW(hwnd, wide(text).as_ptr(), TITLE, MB_OK | MB_ICONWARNING);
}

// The engine keeps canonical paths. Explorer rejects verbatim drive and UNC
// prefixes, so translate those two forms only at the shell boundary.
fn explorer_name(path: &str) -> std::borrow::Cow<'_, str> {
    if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{share}").into();
    }
    if let Some(drive) = path.strip_prefix(r"\\?\") {
        if matches!(
            drive.as_bytes(),
            [b'A'..=b'Z' | b'a'..=b'z', b':', b'\\', ..]
        ) {
            return drive.into();
        }
    }
    path.into()
}

#[test]
fn explorer_names_preserve_filenames_and_other_namespaces() {
    for (input, expected) in [
        (r"\\?\C:\Users\A B\résumé.zip", r"C:\Users\A B\résumé.zip"),
        (r"\\?\UNC\host\share\a.zip", r"\\host\share\a.zip"),
        (r"\\?\Volume{abc}\a.zip", r"\\?\Volume{abc}\a.zip"),
        (r"C:\Downloads\a.zip", r"C:\Downloads\a.zip"),
    ] {
        assert_eq!(explorer_name(input), expected);
    }
}

unsafe fn reveal(hwnd: HWND, item: &Download) {
    // Ask Explorer to select the file. Never execute a downloaded path.
    let file = PathBuf::from(&item.directory).join(&item.file_name);
    if !file.is_file() {
        alert(hwnd, "The file is no longer in its download folder.");
        return;
    }
    let mut pidl = null_mut();
    let name = wide(&explorer_name(&file.to_string_lossy()));
    if SHParseDisplayName(name.as_ptr(), null_mut(), &mut pidl, 0, null_mut()) < 0 {
        alert(hwnd, "Explorer couldn’t locate this file.");
        return;
    }
    let status = SHOpenFolderAndSelectItems(pidl, 0, null(), 0);
    CoTaskMemFree(pidl.cast());
    if status < 0 {
        alert(hwnd, "Couldn’t show this file in Explorer.");
    }
}

unsafe fn control(hwnd: HWND, id: u32) -> HWND {
    GetDlgItem(hwnd, id as i32)
}

unsafe fn layout(hwnd: HWND) {
    let dpi = GetDpiForWindow(hwnd);
    let px = |n| scale(dpi, n);
    let mut r = RECT::default();
    GetClientRect(hwnd, &mut r);
    let w = r.right;
    let h = r.bottom;
    let pos = |id, x, y, width, height| {
        MoveWindow(control(hwnd, id), x, y, width, height, 1);
    };
    pos(URL, px(42), px(117), w - px(225), px(26));
    pos(ADD, w - px(157), px(108), px(130), px(44));
    pos(LIST, px(24), px(206), w - px(48), h - px(288));
    pos(ACTION, w - px(194), h - px(64), px(170), px(42));
    pos(STOP, px(24), h - px(64), px(104), px(42));
    SendMessageW(control(hwnd, LIST), LB_SETITEMHEIGHT, 0, px(78) as isize);
    InvalidateRect(hwnd, null(), 0);
}

unsafe fn actions(hwnd: HWND) {
    let index = SendMessageW(control(hwnd, LIST), LB_GETCURSEL, 0, 0) as usize;
    let state = ITEMS.with_borrow(|items| items.get(index).map(|d| d.state));
    let title = match state {
        Some(State::Completed) => "Show in folder",
        Some(State::Paused) => "Resume",
        Some(State::Failed) => "Retry",
        Some(State::Downloading | State::Preparing | State::Queued) => "Pause",
        _ => "",
    };
    let action = control(hwnd, ACTION);
    SetWindowTextW(action, wide(title).as_ptr());
    ShowWindow(action, if title.is_empty() { SW_HIDE } else { SW_SHOWNA });
    let can_cancel = !matches!(
        state,
        None | Some(State::Completed | State::Canceled | State::Finalizing | State::Pausing)
    );
    ShowWindow(
        control(hwnd, STOP),
        if can_cancel { SW_SHOWNA } else { SW_HIDE },
    );
}

// Only called on a command or while work is pending. No idle timer.
unsafe fn refresh(hwnd: HWND, engine: &Controller) {
    let busy = engine.busy();
    let list = control(hwnd, LIST);
    let mut fresh = engine.list();
    fresh.retain(|d| d.state != State::Canceled);
    PENDING.set(engine.adding());
    fresh.sort_by_key(|d| std::cmp::Reverse(d.added_at_ms));
    let selected = SendMessageW(list, LB_GETCURSEL, 0, 0) as usize;
    let old = ITEMS.replace(fresh);
    let (reset, selection) = ITEMS.with_borrow(|items| {
        let reset = old.len() != items.len()
            || old
                .iter()
                .zip(items)
                .any(|(a, b)| a.id != b.id || a.file_name != b.file_name);
        let selection = if old.len() < items.len() {
            0
        } else {
            old.get(selected)
                .and_then(|before| items.iter().position(|d| d.id == before.id))
                .unwrap_or(0)
        };
        (reset, selection)
    });
    if reset {
        SendMessageW(list, WM_SETREDRAW, 0, 0);
        SendMessageW(list, LB_RESETCONTENT, 0, 0);
        ITEMS.with_borrow(|items| {
            for item in items {
                let name = wide(&item.file_name);
                SendMessageW(list, LB_ADDSTRING, 0, name.as_ptr() as isize);
            }
        });
        SendMessageW(list, LB_SETCURSEL, selection, 0);
        SendMessageW(list, WM_SETREDRAW, 1, 0);
    }
    ShowWindow(
        list,
        if ITEMS.with_borrow(Vec::is_empty) {
            SW_HIDE
        } else {
            SW_SHOWNA
        },
    );
    InvalidateRect(list, null(), 0);
    InvalidateRect(hwnd, null(), 0);
    actions(hwnd);
    if busy {
        SetTimer(hwnd, CLOCK, 160, None);
    } else {
        KillTimer(hwnd, CLOCK);
    }
    let errors = std::iter::from_fn(|| engine.poll()).collect::<Vec<_>>();
    if !errors.is_empty() {
        alert(hwnd, &errors.join("\n"));
    }
}

unsafe fn command(hwnd: HWND, id: u32, engine: &Controller) {
    if id == ADD {
        let edit = control(hwnd, URL);
        let mut buf = vec![0u16; GetWindowTextLengthW(edit) as usize + 1];
        let len = GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32);
        let url = String::from_utf16_lossy(&buf[..len as usize]);
        SetFocus(edit);
        if url.trim().is_empty() {
            return;
        }
        engine.add(url.trim().to_owned());
        SetWindowTextW(edit, w!(""));
    } else if id == LIST {
        actions(hwnd);
        return;
    } else {
        let index = SendMessageW(control(hwnd, LIST), LB_GETCURSEL, 0, 0) as usize;
        let Some(item) = ITEMS.with_borrow(|rows| rows.get(index).cloned()) else {
            return;
        };
        match (id, item.state) {
            (ACTION, State::Completed) => reveal(hwnd, &item),
            (
                ACTION,
                State::Downloading
                | State::Preparing
                | State::Queued
                | State::Failed
                | State::Paused,
            ) => engine.toggle(&item.id),
            (
                STOP,
                State::Downloading
                | State::Preparing
                | State::Queued
                | State::Failed
                | State::Paused,
            ) => {
                let question = wide(&format!(
                    "Cancel {} and discard its partial download?",
                    item.file_name
                ));
                if MessageBoxW(
                    hwnd,
                    question.as_ptr(),
                    TITLE,
                    MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
                ) == IDYES
                {
                    engine.cancel(&item.id);
                }
            }
            _ => return,
        }
    }
    refresh(hwnd, engine);
}

unsafe fn work_area(hwnd: HWND) -> RECT {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    if GetMonitorInfoW(monitor, &mut info) == 0 {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            (&mut info.rcWork as *mut RECT).cast(),
            0,
        );
    }
    info.rcWork
}

unsafe extern "system" fn window(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_GETMINMAXINFO => {
            let dpi = GetDpiForWindow(hwnd);
            let area = work_area(hwnd);
            (*(lp as *mut MINMAXINFO)).ptMinTrackSize = POINT {
                x: scale(dpi, 510).min(area.right - area.left),
                y: scale(dpi, 435).min(area.bottom - area.top),
            };
        }
        WM_DPICHANGED => {
            let r = &*(lp as *const RECT);
            SetWindowPos(
                hwnd,
                null_mut(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            PostMessageW(hwnd, COMMAND, URL as usize, 0);
        }
        WM_SIZE if wp != SIZE_MINIMIZED as usize => layout(hwnd),
        WM_COMMAND => {
            let id = wp as u32 & 0xffff;
            let event = (wp >> 16) as u32;
            let action = match (id, event) {
                (LIST, LBN_DBLCLK) => ACTION,
                (LIST, LBN_SELCHANGE) | (ADD | ACTION | STOP, BN_CLICKED) => id,
                _ => return 0,
            };
            PostMessageW(hwnd, COMMAND, action as usize, 0);
        }
        WM_MEASUREITEM => {
            (*(lp as *mut MEASUREITEMSTRUCT)).itemHeight = scale(GetDpiForWindow(hwnd), 78) as u32
        }
        WM_DRAWITEM => {
            paint::item(&*(lp as *const DRAWITEMSTRUCT), GetDpiForWindow(hwnd));
            return 1;
        }
        WM_CTLCOLORLISTBOX => {
            SetDCBrushColor(wp as HDC, paint::PAPER);
            return GetStockObject(DC_BRUSH) as isize;
        }
        WM_PAINT => paint::window(hwnd),
        WM_ERASEBKGND => return 1,
        WM_CLOSE => {
            PostMessageW(hwnd, CLOSE, 0, 0);
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

unsafe fn build(hwnd: HWND) -> Result<(), String> {
    for (id, class, label, style) in [
        (URL, w!("EDIT"), w!(""), ES_AUTOHSCROLL as u32),
        (ADD, w!("BUTTON"), w!("Download"), BS_OWNERDRAW as u32),
        (
            LIST,
            w!("LISTBOX"),
            w!("Downloads"),
            WS_VSCROLL
                | (LBS_HASSTRINGS | LBS_OWNERDRAWFIXED | LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32,
        ),
        (ACTION, w!("BUTTON"), w!("Pause"), BS_OWNERDRAW as u32),
        (STOP, w!("BUTTON"), w!("Cancel"), BS_OWNERDRAW as u32),
    ] {
        let child = CreateWindowExW(
            0,
            class,
            label,
            WS_CHILD | WS_TABSTOP | WS_VISIBLE | style,
            0,
            0,
            0,
            0,
            hwnd,
            id as usize as HMENU,
            GetModuleHandleW(null()),
            null(),
        );
        if child.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    let edit = control(hwnd, URL);
    SendMessageW(edit, EM_SETCUEBANNER, 1, w!("Paste a link") as isize);
    SendMessageW(edit, EM_SETLIMITTEXT, 32767, 0);
    layout(hwnd);
    Ok(())
}

unsafe fn focus_url(edit: HWND) {
    SetFocus(edit);
    SendMessageW(edit, EM_SETSEL, 0, -1);
}

unsafe fn pump(hwnd: HWND, engine: &Controller) {
    let edit = control(hwnd, URL);
    let list = control(hwnd, LIST);
    let set_font = || {
        let font = paint::font(GetDpiForWindow(hwnd), 17, 400);
        SendMessageW(edit, WM_SETFONT, font as usize, 1);
        font
    };
    let mut font = set_font();
    refresh(hwnd, engine);
    ShowWindow(hwnd, SW_SHOW);
    focus_url(edit);
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        if msg.hwnd == hwnd && msg.message == CLOSE {
            match engine.try_shutdown() {
                Ok(()) => {
                    DestroyWindow(hwnd);
                }
                Err(error) => {
                    alert(hwnd, &error);
                    refresh(hwnd, engine);
                }
            }
            continue;
        }
        if msg.hwnd == hwnd && msg.message == COMMAND {
            if msg.wParam == URL as usize {
                let old = std::mem::replace(&mut font, set_font());
                DeleteObject(old);
            } else {
                command(hwnd, msg.wParam as u32, engine);
            }
            continue;
        }
        if msg.hwnd == hwnd && msg.message == WM_TIMER && msg.wParam == CLOCK {
            refresh(hwnd, engine);
            continue;
        }
        if msg.message == WM_KEYDOWN {
            let key = msg.wParam as u16;
            if key == VK_L && GetKeyState(VK_CONTROL as i32) < 0 {
                focus_url(edit);
                continue;
            }
            let action = match (msg.hwnd, key) {
                (h, VK_RETURN) if h == edit => Some(ADD),
                (h, VK_RETURN | VK_SPACE) if h == list => Some(ACTION),
                (h, VK_DELETE) if h == list => Some(STOP),
                _ => None,
            };
            if let Some(id) = action {
                if msg.lParam & (1 << 30) == 0 {
                    command(hwnd, id, engine);
                }
                continue;
            }
            if key == VK_TAB {
                let next =
                    GetNextDlgTabItem(hwnd, msg.hwnd, (GetKeyState(VK_SHIFT as i32) < 0) as i32);
                if !next.is_null() {
                    SetFocus(next);
                }
                continue;
            }
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    DeleteObject(font);
}

unsafe fn start() -> Result<(), String> {
    let state = folder(&FOLDERID_LocalAppData)?.join("com.bybodo.bododownload.native");
    let engine = Controller::open(state, folder(&FOLDERID_Downloads)?)?;
    let instance = GetModuleHandleW(null());
    let icon = paint::logo();
    let class = WNDCLASSW {
        lpfnWndProc: Some(window),
        hInstance: instance,
        lpszClassName: CLASS,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hIcon: icon,
        ..Default::default()
    };
    if RegisterClassW(&class) == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let dpi = GetDpiForSystem();
    let hwnd = CreateWindowExW(
        0,
        CLASS,
        TITLE,
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        scale(dpi, 720),
        scale(dpi, 600),
        null_mut(),
        null_mut(),
        instance,
        null(),
    );
    if hwnd.is_null() {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let area = work_area(hwnd);
    let dpi = GetDpiForWindow(hwnd);
    let w = scale(dpi, 720).min(area.right - area.left);
    let h = scale(dpi, 600).min(area.bottom - area.top);
    SetWindowPos(
        hwnd,
        null_mut(),
        area.left + (area.right - area.left - w) / 2,
        area.top + (area.bottom - area.top - h) / 2,
        w,
        h,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    let built = build(hwnd);
    if built.is_ok() {
        pump(hwnd, &engine);
    } else {
        DestroyWindow(hwnd);
    }
    UnregisterClassW(CLASS, instance);
    DestroyIcon(icon);
    engine.shutdown();
    built
}

pub fn run() {
    // All Win32 UI/COM objects are created, accessed and released on this thread.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let com = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        if let Err(error) = start() {
            alert(null_mut(), &error);
        }
        if com >= 0 {
            CoUninitialize();
        }
    }
}

//! One UI thread owns the HWNDs. The engine never receives a window handle.
//! Window callbacks can be reentrant, so they only read snapshots or post a
//! command. All changes to the snapshot happen in the outer message loop.
mod shell;
use crate::controller::Controller;
use bododownload_engine::{Download, DownloadState as State};
use shell::*;
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, AtomicIsize, Ordering},
        mpsc, Arc,
    },
    time::Instant,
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

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn scale(dpi: u32, n: i32) -> i32 {
    (n * dpi as i32 + 48) / 96
}

unsafe fn alert(hwnd: HWND, text: &str) {
    MessageBoxW(hwnd, wide(text).as_ptr(), TITLE, MB_OK | MB_ICONWARNING);
}

use crate::{
    draw_queue::Canvas,
    layout::{self, Command, Layout, Ui},
    native_view::{self, Action, QueueView, ReadyOptions, ReadyView},
};
use bododownload_engine::Engine;
use tokio::runtime::Handle;

const TITLE: *const u16 = w!("BodoDownload");
const CLASS: *const u16 = w!("BodoDownloadNative");
const EDIT_ID: usize = 101;
const UPDATE: u32 = WM_APP + 1;
const CLOSE: u32 = WM_APP + 2;
const SHOW: u32 = WM_APP + 3;
const HIDE: u32 = WM_APP + 4;
const INPUT: u32 = WM_APP + 5;
const RESIZE: u32 = WM_APP + 6;
const QUIT: u32 = WM_APP + 7;
const OPEN_APP: u32 = WM_APP + 8;
const MINIMIZE_QUEUE: u32 = WM_APP + 9;
const MENU_FULL: usize = 0x1010;
const CLOCK: usize = 1;

#[derive(Clone, Debug)]
pub enum Panel {
    Settings,
    Theme,
    Add(String),
    Select,
    Ready,
    Details(String),
    FullApp,
    Update(String),
    Closed,
}
type Callback = Box<dyn Fn(Panel) + Send + Sync>;

enum HostMessage {
    Update(Option<String>, bool),
    Notice(String),
}

#[derive(Clone)]
pub struct NativeWindow {
    hwnd: Arc<AtomicIsize>,
    inbox: mpsc::Sender<HostMessage>,
}
/// Set once the app has a tray icon: closing the window then hides it instead of quitting.
static IN_TRAY: AtomicBool = AtomicBool::new(false);

pub fn keep_in_tray(on: bool) {
    IN_TRAY.store(on, Ordering::Release);
}

impl NativeWindow {
    fn post(&self, message: u32) {
        let hwnd = self.hwnd.load(Ordering::Acquire) as HWND;
        if !hwnd.is_null() {
            unsafe {
                PostMessageW(hwnd, message, 0, 0);
            }
        }
    }
    pub fn show(&self) {
        self.post(SHOW);
    }
    pub fn minimize(&self) {
        self.post(MINIMIZE_QUEUE);
    }
    pub fn hide(&self) {
        self.post(HIDE);
    }
    pub fn close(&self) {
        self.post(QUIT);
    }
    pub fn offer_update(&self, version: Option<String>, staged: bool) {
        let _ = self.inbox.send(HostMessage::Update(version, staged));
        self.refresh();
    }
    pub fn notify(&self, message: String) {
        let _ = self.inbox.send(HostMessage::Notice(message));
        self.refresh();
    }
    pub fn refresh(&self) {
        self.post(UPDATE);
    }
}

/// New native views borrow the app runtime. No second store or queue is opened.
pub fn start(
    engine: Engine,
    handle: Handle,
    output: PathBuf,
    prefs: Option<PathBuf>,
    initially_visible: bool,
    callback: impl Fn(Panel) + Send + Sync + 'static,
) -> Result<NativeWindow, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("BodoDownload UI".into())
        .spawn(move || {
            let result = Controller::attach(engine, handle, output).and_then(|controller| {
                launch(
                    controller,
                    prefs,
                    initially_visible,
                    Some(Box::new(callback)),
                    Some(&tx),
                )
            });
            if let Err(error) = result {
                let _ = tx.send(Err(error));
            }
        })
        .map_err(|e| e.to_string())?;
    rx.recv()
        .map_err(|_| "Windows queue exited during startup.".to_string())?
}

struct Surface {
    canvas: Canvas,
    width: i32,
    height: i32,
}
thread_local! {
    static FRAME: RefCell<Option<Surface>> = const { RefCell::new(None) };
    static EDIT_COLORS: Cell<(u32,u32)> = const { Cell::new((0xffffff,0x111110)) };
    // Win32 dispatches posted messages itself in a nested sizing, menu or
    // confirmation loop. Replay any host commands after control returns.
    static DEFERRED: RefCell<std::collections::VecDeque<u32>> = const {RefCell::new(std::collections::VecDeque::new())};
    static HAND: Cell<bool> = const {Cell::new(false)};
}

unsafe fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let dc = BeginPaint(hwnd, &mut ps);
    FRAME.with_borrow(|current| {
        let Some(surface) = current else { return };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: surface.width,
                biHeight: -surface.height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        SetDIBitsToDevice(
            dc,
            0,
            0,
            surface.width as u32,
            surface.height as u32,
            0,
            0,
            0,
            surface.height as u32,
            surface.canvas.bgra().as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
        );
        crate::win_text::draw_fallbacks(dc, &surface.canvas, GetDpiForWindow(hwnd) as f32 / 96.);
    });
    EndPaint(hwnd, &ps);
}

unsafe extern "system" fn window(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SYSCOMMAND if wp & 0xfff0 == MENU_FULL => {
            PostMessageW(hwnd, OPEN_APP, 0, 0);
        }
        WM_GETMINMAXINFO => {
            let dpi = GetDpiForWindow(hwnd);
            let area = work_area(hwnd);
            (*(lp as *mut MINMAXINFO)).ptMinTrackSize = POINT {
                x: scale(dpi, 480).min(area.right - area.left),
                y: scale(dpi, 440).min(area.bottom - area.top),
            };
        }
        WM_SETTINGCHANGE => {
            PostMessageW(hwnd, UPDATE, 0, 0);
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
            PostMessageW(hwnd, RESIZE, 0, 0);
        }
        UPDATE | SHOW | HIDE | CLOSE | QUIT | MINIMIZE_QUEUE | RESIZE | INPUT | OPEN_APP => {
            DEFERRED.with_borrow_mut(|pending| {
                if pending.back() != Some(&msg) {
                    pending.push_back(msg);
                }
            });
        }
        WM_SIZE | WM_EXITSIZEMOVE => {
            PostMessageW(hwnd, RESIZE, 0, 0);
        }
        WM_COMMAND if wp & 0xffff == EDIT_ID => {
            if matches!((wp >> 16) as u32, EN_CHANGE | EN_SETFOCUS | EN_KILLFOCUS) {
                PostMessageW(hwnd, INPUT, 0, 0);
            }
        }
        WM_CTLCOLOREDIT => {
            let (bg, ink) = EDIT_COLORS.get();
            let bgr = |rgb: u32| rgb.swap_bytes() >> 8;
            SetTextColor(wp as HDC, bgr(ink));
            SetBkColor(wp as HDC, bgr(bg));
            SetDCBrushColor(wp as HDC, bgr(bg));
            return GetStockObject(DC_BRUSH) as isize;
        }
        WM_SETCURSOR if lp as u16 == HTCLIENT as u16 && wp as HWND == hwnd && HAND.get() => {
            SetCursor(LoadCursorW(null_mut(), IDC_HAND));
            return 1;
        }
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return 1,
        WM_CLOSE => {
            PostMessageW(hwnd, CLOSE, 0, 0);
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

struct View {
    hwnd: HWND,
    edit: HWND,
    font: HFONT,
    dpi: u32,
    edit_pos: Option<[i32; 4]>,
    controller: Controller,
    callback: Option<Callback>,
    prefs: Option<PathBuf>,
    connections: Option<usize>,
    items: Vec<Download>,
    queue: QueueView,
    ready: Option<ReadyView>,
    options: ReadyOptions,
    url: String,
    ui: Ui,
    layout: Layout,
    down: Option<Command>,
    drag: Option<Drag>,
    notice: Option<(String, Instant)>,
}

/// A drag-select box in progress. Its corner and the rows it has seen are in list coordinates
/// (screen y plus scroll), so the box keeps its rows while the list scrolls under it.
struct Drag {
    start: (f32, f32),
    base: Vec<String>,
    seen: Vec<(String, [f32; 4])>,
    active: bool,
}

impl View {
    fn preferences(&mut self) {
        use windows_sys::Win32::Graphics::Dwm::{
            DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE,
        };
        let prefs = self
            .prefs
            .as_ref()
            .and_then(|path| std::fs::File::open(path).ok())
            .and_then(|file| {
                serde_json::from_reader::<_, serde_json::Value>(std::io::Read::take(file, 1024))
                    .ok()
            })
            .unwrap_or_default();
        self.connections = prefs["connections"]
            .as_u64()
            .filter(|n| (1..=64).contains(n))
            .map(|n| n as usize);
        let saved = prefs["resolved"].as_str().unwrap_or("lime");
        let theme = if prefs["appearance"].as_str().unwrap_or("auto") == "auto" {
            match (saved, system_dark()) {
                ("lime" | "lime-night", Some(true)) => "lime-night",
                ("lime" | "lime-night", Some(false)) => "lime",
                ("mono" | "monodark", Some(true)) => "monodark",
                ("mono" | "monodark", Some(false)) => "mono",
                _ => saved,
            }
        } else {
            saved
        };
        if self.ui.theme != theme {
            self.ui.theme = theme.to_owned();
            self.ui.dark = layout::dark(theme);
            let dark = i32::from(self.ui.dark);
            unsafe {
                DwmSetWindowAttribute(
                    self.hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                    (&dark as *const i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
            }
        }
    }

    fn notice(&mut self, message: &str) {
        self.notice = Some((message.to_string(), Instant::now()));
    }

    fn panel(&mut self, panel: Panel) {
        if let Some(callback) = &self.callback {
            callback(panel);
        } else {
            self.notice("Open the installed BodoDownload app for this option.");
        }
    }

    unsafe fn refresh(&mut self) {
        let busy = self.controller.busy();
        if let Some(error) = self.controller.poll() {
            self.notice(&error);
        }
        let settings = self.controller.settings();
        self.ui.limit = settings.max_active;
        self.items = self.controller.list();
        let time = now();
        self.queue = native_view::project(&self.items, time, settings.queue_held);
        if self.ready.is_some() {
            self.ready = Some(native_view::ready(&self.items, time, &self.options));
        }
        self.ui.selected.retain(|id| {
            self.items
                .iter()
                .any(|item| &item.id == id && selectable(item))
        });
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, when)| when.elapsed().as_secs() >= 5)
        {
            self.notice = None;
        }
        self.ui.status = if self.controller.adding() {
            "Checking link…".into()
        } else {
            self.notice
                .as_ref()
                .map(|(s, _)| s.clone())
                .unwrap_or_default()
        };
        if busy || self.notice.is_some() {
            SetTimer(self.hwnd, CLOCK, if busy { 180 } else { 500 }, None);
        } else {
            KillTimer(self.hwnd, CLOCK);
        }
        self.render();
    }

    unsafe fn render(&mut self) {
        let mut bounds = RECT::default();
        GetClientRect(self.hwnd, &mut bounds);
        let (w, h) = (bounds.right, bounds.bottom);
        if w <= 0 || h <= 0 || IsIconic(self.hwnd) != 0 {
            return;
        }
        let dpi = GetDpiForWindow(self.hwnd).max(1);
        let factor = dpi as f32 / 96.;
        if self.dpi != dpi {
            let font = CreateFontW(
                -scale(dpi, 15),
                0,
                0,
                0,
                500,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                0,
                0,
                CLEARTYPE_QUALITY.into(),
                0,
                w!("Geist"),
            );
            SendMessageW(self.edit, WM_SETFONT, font as usize, 1);
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
            self.font = font;
            self.dpi = dpi;
            self.edit_pos = None;
        }
        self.ui.focused = GetFocus() == self.edit;
        self.ui.typed = if self.ready.is_some() {
            !self.options.query.is_empty()
        } else {
            !self.url.trim().is_empty()
        };
        let ready = self.ready.as_ref().map(|r| (r, &self.options));
        self.layout = FRAME.with_borrow_mut(|frame| {
            let frame = frame.get_or_insert_with(|| Surface {
                canvas: Canvas::new(w as u32, h as u32, factor),
                width: w,
                height: h,
            });
            frame.width = w;
            frame.height = h;
            frame.canvas.resize(w as u32, h as u32, factor);
            let draw = |canvas: &mut Canvas, ui: &Ui| {
                layout::draw(
                    canvas,
                    w as f32 / factor,
                    h as f32 / factor,
                    &self.queue,
                    ready,
                    ui,
                )
            };
            let layout = draw(&mut frame.canvas, &self.ui);
            if self.ui.scroll > layout.max_scroll {
                self.ui.scroll = layout.max_scroll;
                return draw(&mut frame.canvas, &self.ui);
            }
            layout
        });
        let colors = layout::input_colors(&self.ui.theme, self.ui.dark);
        if EDIT_COLORS.replace(colors) != colors {
            InvalidateRect(self.edit, null(), 1);
        }
        let edit = self
            .layout
            .edit
            .filter(|_| self.ui.focused || self.ui.typed)
            .map(|r| r.map(|v| (v * factor).round() as i32));
        if edit != self.edit_pos {
            self.edit_pos = edit;
            if let Some([x, y, width, height]) = edit {
                let font_height = scale(dpi, 21).min(height);
                SetWindowPos(
                    self.edit,
                    null_mut(),
                    x,
                    y + (height - font_height) / 2,
                    width,
                    font_height,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
                );
            } else {
                if self.ui.focused {
                    SetFocus(self.hwnd);
                }
                ShowWindow(self.edit, SW_HIDE);
            }
        }
        InvalidateRect(self.hwnd, null(), 0);
    }

    unsafe fn read_input(&mut self) {
        let mut buf = vec![0; GetWindowTextLengthW(self.edit) as usize + 1];
        let count = GetWindowTextW(self.edit, buf.as_mut_ptr(), buf.len() as i32);
        let text = String::from_utf16_lossy(&buf[..count as usize]);
        if self.ready.is_some() {
            if text != self.options.query {
                self.ui.scroll = 0.;
                self.options.query = text;
                self.ready = Some(native_view::ready(&self.items, now(), &self.options));
            }
        } else {
            self.url = text;
        }
        if GetFocus() == self.edit {
            self.ui.keyboard = None
        }
        self.render();
    }

    unsafe fn tab(&mut self, history: bool) {
        self.ui.selected.clear();
        self.ui.keyboard = None;
        self.ui.scroll = 0.;
        self.ready = history.then(ReadyView::default);
        let (cue, value) = if history {
            (w!("Search files"), &self.options.query)
        } else {
            (w!("Paste a link"), &self.url)
        };
        SetWindowTextW(self.edit, wide(value).as_ptr());
        SendMessageW(self.edit, EM_SETCUEBANNER, 1, cue as isize);
    }

    unsafe fn cancel(&mut self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        let message = if let [id] = ids {
            let Some(item) = self.items.iter().find(|i| &i.id == id && selectable(i)) else {
                return;
            };
            format!(
                "Cancel {} and discard its partial download?",
                item.file_name
            )
        } else {
            format!(
                "Cancel {} downloads and discard their partial files?",
                ids.len()
            )
        };
        if MessageBoxW(
            self.hwnd,
            wide(&message).as_ptr(),
            TITLE,
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
        ) == IDYES
        {
            for id in ids {
                self.controller.cancel(id);
            }
            self.ui.selected.clear();
        }
    }

    unsafe fn activate(&mut self, command: Command) {
        use Command::*;
        // A keyboard shortcut in file history must never affect pending downloads.
        if self.ready.is_some()
            && matches!(
                command,
                PauseAll
                    | ResumeAll
                    | SelectAll
                    | Select(_)
                    | PauseSelected
                    | ResumeSelected
                    | CancelSelected
            )
        {
            return;
        }
        self.notice = None;
        match command {
            All | Ready => self.tab(command == Ready),
            FullApp => self.panel(Panel::FullApp),
            Install(version) => self.panel(Panel::Update(version)),
            Later => self.ui.dismiss_update(),
            Settings => self.panel(Panel::Settings),
            More => self.panel(Panel::Add(self.url.clone())),
            Add => {
                if self.ready.is_some() {
                    return;
                }
                self.read_input();
                if let Some(url) = url::Url::parse(self.url.trim()).ok().filter(|url| {
                    matches!(url.scheme(), "http" | "https")
                        && url.has_host()
                        && url.username().is_empty()
                        && url.password().is_none()
                }) {
                    self.controller.add_with_limit(url.into(), self.connections);
                    self.url.clear();
                    SetFocus(self.hwnd);
                    SetWindowTextW(self.edit, w!(""));
                    self.ui.scroll = 0.;
                } else {
                    self.focus_input();
                    self.notice("Paste an HTTP or HTTPS link.");
                }
            }
            Minus | Plus => self
                .controller
                .change_limit(if command == Minus { -1 } else { 1 }),
            PauseAll | ResumeAll => {
                let ids = self
                    .items
                    .iter()
                    .filter(|i| selectable(i))
                    .map(|i| i.id.clone())
                    .collect();
                self.controller.apply_to(ids, command == PauseAll);
            }
            SelectAll => {
                if !self.ui.selected.is_empty() {
                    self.ui.selected.clear();
                } else {
                    self.ui.selected = self
                        .items
                        .iter()
                        .filter(|i| selectable(i))
                        .map(|i| i.id.clone())
                        .collect();
                }
            }
            Select(id) => {
                if let Some(index) = self.ui.selected.iter().position(|x| x == &id) {
                    self.ui.selected.remove(index);
                } else {
                    self.ui.selected.push(id);
                }
            }
            Deselect => self.ui.selected.clear(),
            CancelSelected => self.cancel(&self.ui.selected.clone()),
            PauseSelected | ResumeSelected => {
                self.controller.apply_to(
                    std::mem::take(&mut self.ui.selected),
                    command == PauseSelected,
                );
            }
            Row(id, Action::FreshLink) | Details(id) => {
                if self.callback.is_some() {
                    self.panel(Panel::Details(id));
                } else if let Some(item) = self.items.iter().find(|i| i.id == id) {
                    if item.state == State::Completed {
                        reveal(self.hwnd, item);
                    } else if selectable(item) {
                        self.menu(id);
                    }
                }
            }
            Row(id, Action::Reveal) => {
                if let Some(item) = self
                    .items
                    .iter()
                    .find(|i| i.id == id && i.state == State::Completed)
                {
                    reveal(self.hwnd, item);
                }
            }
            Row(id, action) => self.controller.apply_to(vec![id], action == Action::Pause),
            Sort(key) => {
                self.options.sort_by(key);
                self.ui.scroll = 0.;
            }
            Filter(kind) => {
                self.options.toggle_kind(kind);
                self.ui.scroll = 0.;
            }
            Clear => {
                self.options = ReadyOptions::default();
                self.tab(true);
            }
        }
        self.refresh();
    }

    unsafe fn menu(&mut self, id: String) {
        let Some(item) = self.items.iter().find(|i| i.id == id) else {
            return;
        };
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let action = match item.state {
            State::Downloading | State::Queued | State::Preparing => {
                Some((w!("Pause"), Action::Pause))
            }
            State::Paused => Some((w!("Resume"), Action::Resume)),
            State::Failed if self.callback.is_some() && native_view::link_expired(item) => {
                Some((w!("Replace link…"), Action::FreshLink))
            }
            State::Failed => Some((w!("Retry"), Action::Retry)),
            State::Completed => Some((w!("Show in folder"), Action::Reveal)),
            _ => None,
        };
        if let Some((label, _)) = action {
            AppendMenuW(menu, MF_STRING, 1, label);
        }
        if self.callback.is_some() {
            AppendMenuW(menu, MF_STRING, 2, w!("Details…"));
        }
        if selectable(item) {
            AppendMenuW(menu, MF_STRING, 3, w!("Cancel download…"));
        }
        let mut p = POINT::default();
        GetCursorPos(&mut p);
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            p.x,
            p.y,
            0,
            self.hwnd,
            null(),
        );
        DestroyMenu(menu);
        match choice {
            1 => {
                if let Some((_, action)) = action {
                    self.activate(Command::Row(id, action));
                }
            }
            2 => self.panel(Panel::Details(id)),
            3 => {
                self.cancel(&[id]);
                self.refresh();
            }
            _ => {}
        }
    }

    /// The selection bar's actions, for a right-click on any selected row.
    unsafe fn bulk_menu(&mut self) {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let count = self.ui.selected.len();
        let states: Vec<State> = self
            .items
            .iter()
            .filter(|i| self.ui.selected.contains(&i.id))
            .map(|i| i.state)
            .collect();
        let running = states
            .iter()
            .any(|s| matches!(s, State::Downloading | State::Queued | State::Preparing));
        let paused = states
            .iter()
            .any(|s| matches!(s, State::Paused | State::Failed));
        let label = |text: String| wide(&text);
        let pause = label(format!("Pause {count} downloads"));
        let resume = label(format!("Resume {count} downloads"));
        let cancel = label(format!("Cancel {count} downloads…"));
        AppendMenuW(
            menu,
            MF_STRING | if running { 0 } else { MF_GRAYED },
            1,
            pause.as_ptr(),
        );
        AppendMenuW(
            menu,
            MF_STRING | if paused { 0 } else { MF_GRAYED },
            2,
            resume.as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, 3, cancel.as_ptr());
        AppendMenuW(menu, MF_STRING, 4, w!("Clear selection"));
        let mut p = POINT::default();
        GetCursorPos(&mut p);
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            p.x,
            p.y,
            0,
            self.hwnd,
            null(),
        );
        DestroyMenu(menu);
        let command = match choice {
            1 => Command::PauseSelected,
            2 => Command::ResumeSelected,
            3 => Command::CancelSelected,
            4 => Command::Deselect,
            _ => return,
        };
        self.activate(command);
        self.refresh();
    }

    fn hit(&self, point: Option<(f32, f32)>) -> Option<Command> {
        let (x, y) = point?;
        self.layout
            .hits
            .iter()
            .rev()
            .find(|hit| hit.contains(x, y))
            .map(|hit| hit.command.clone())
    }

    unsafe fn mouse(&mut self, m: &MSG) {
        let scale = 96. / self.dpi as f32;
        let pos = Some((
            m.lParam as i16 as f32 * scale,
            (m.lParam >> 16) as i16 as f32 * scale,
        ));
        let command = self.hit(pos);
        let old = self.hit(self.ui.mouse);
        self.ui.mouse = pos;
        match m.message {
            WM_MOUSEMOVE => {
                // Windows can take the mouse away mid-drag (Alt+Tab, a menu, a release it never
                // reported). With no button held, the box is over.
                const MK_LBUTTON: usize = 0x0001;
                if self.drag.is_some() && m.wParam & MK_LBUTTON == 0 {
                    self.drag = None;
                    self.down = None;
                    ReleaseCapture();
                    if self.ui.marquee.take().is_some() {
                        self.render();
                    }
                }
                if let (Some(drag), Some((x, y))) = (self.drag.as_mut(), pos) {
                    if !drag.active {
                        let (sx, sy) = drag.start;
                        if (x - sx).hypot(y + self.ui.scroll - sy) >= 4. {
                            drag.active = true;
                            self.down = None;
                        }
                    }
                    if drag.active {
                        self.drag_to(x, y);
                        return;
                    }
                }
                if HAND.replace(command.is_some()) != command.is_some() {
                    SetCursor(LoadCursorW(
                        null_mut(),
                        if command.is_some() {
                            IDC_HAND
                        } else {
                            IDC_ARROW
                        },
                    ));
                }
                if old != command {
                    self.render();
                }
            }
            WM_LBUTTONDOWN => {
                self.ui.keyboard = None;
                // Pressing a row body or empty space may grow into a drag-select box. History
                // rows can't be selected, so it only starts in the queue.
                let row_or_space = self.ready.is_none()
                    && matches!(
                        command,
                        None | Some(Command::Details(_)) | Some(Command::Select(_))
                    );
                // Ctrl or Shift adds to the selection instead of replacing it.
                let additive =
                    GetKeyState(VK_CONTROL as i32) < 0 || GetKeyState(VK_SHIFT as i32) < 0;
                let base = if additive {
                    self.ui.selected.clone()
                } else {
                    Vec::new()
                };
                let scroll = self.ui.scroll;
                self.drag = pos
                    .filter(|&(_, y)| row_or_space && y > layout::TOP)
                    .map(|(x, y)| Drag {
                        start: (x, y + scroll),
                        base,
                        seen: Vec::new(),
                        active: false,
                    });
                self.down = command;
                SetFocus(self.hwnd);
                SetCapture(self.hwnd);
            }
            WM_LBUTTONUP => {
                ReleaseCapture();
                if self.drag.take().is_some_and(|drag| drag.active) {
                    // The box chose the selection; the press under it is not a click.
                    self.down = None;
                    self.ui.marquee = None;
                    self.render();
                    return;
                }
                let down = self.down.take();
                if let Some(command) = command.filter(|c| Some(c) == down.as_ref()) {
                    self.activate(command);
                } else if down.is_none() {
                    if let (Some([x, y, w, _]), Some((mx, my))) = (self.layout.edit, pos) {
                        if mx >= x - 44. && mx < x + w && (my - y).abs() < 36. {
                            self.show_input();
                        }
                    }
                }
            }
            WM_RBUTTONUP => {
                if let (Some([x, y, w, _]), Some((mx, my))) = (self.layout.edit, pos) {
                    if mx >= x - 44. && mx < x + w && (my - y).abs() < 36. {
                        self.show_input();
                        let mut p = POINT::default();
                        GetCursorPos(&mut p);
                        SendMessageW(
                            self.edit,
                            WM_CONTEXTMENU,
                            self.edit as usize,
                            (p.x as u16 as isize) | ((p.y as u16 as isize) << 16),
                        );
                        return;
                    }
                }
                if let Some(id) = command.as_ref().and_then(row_id) {
                    // Right-clicking one of several selected rows acts on all of them.
                    if self.ui.selected.len() > 1 && self.ui.selected.iter().any(|s| s == id) {
                        self.bulk_menu();
                    } else {
                        self.menu(id.to_owned());
                    }
                }
            }
            _ => {}
        }
    }

    unsafe fn drag_to(&mut self, x: f32, y: f32) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        // Rows on screen now, measured against the scroll the last frame was drawn with.
        layout::remember_rows(
            &mut drag.seen,
            layout::row_rects(&self.layout, self.ui.scroll),
        );
        // Above the list or near the bottom, the list scrolls toward the pointer.
        let mut bounds = RECT::default();
        GetClientRect(self.hwnd, &mut bounds);
        let height = bounds.bottom as f32 * 96. / self.dpi.max(1) as f32;
        let edge = if y < layout::TOP + 24. {
            -(layout::TOP + 24. - y).min(40.)
        } else if y > height - 24. {
            (y - height + 24.).min(40.)
        } else {
            0.
        };
        self.ui.scroll = (self.ui.scroll + edge * 0.5).clamp(0., self.layout.max_scroll);
        let scroll = self.ui.scroll;
        let (sx, sy) = drag.start;
        let (cx, cy) = (x, y + scroll);
        let area = [sx.min(cx), sy.min(cy), (sx - cx).abs(), (sy - cy).abs()];
        let mut selected = drag.base.clone();
        for id in layout::marquee_hits(&drag.seen, area) {
            if !selected.contains(&id) {
                selected.push(id);
            }
        }
        self.ui.selected = selected;
        self.ui.marquee = Some([area[0], area[1] - scroll, area[2], area[3]]);
        self.render();
    }

    unsafe fn scroll(&mut self, delta: f32) {
        let target = (self.ui.scroll + delta).clamp(0., self.layout.max_scroll);
        if self.ui.scroll != target {
            self.ui.scroll = target;
            self.render();
        }
    }

    unsafe fn show_input(&mut self) {
        if self.layout.edit.is_some() {
            // Paint the placeholder with the same theme and font as the queue.
            // Windows owns text editing, clipboard commands, selection and IME.
            ShowWindow(self.edit, SW_SHOWNA);
            SetFocus(self.edit);
            self.render();
        }
    }

    unsafe fn focus_input(&mut self) {
        self.ui.scroll = 0.;
        self.ui.keyboard = None;
        self.render();
        self.show_input();
        SendMessageW(self.edit, EM_SETSEL, 0, -1);
    }

    unsafe fn key(&mut self, m: &MSG) -> bool {
        let key = m.wParam as u16;
        let input = GetFocus() == self.edit;
        let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
        let repeated = m.lParam & (1 << 30) != 0;
        match key {
            VK_L if ctrl => {
                if self.ready.is_some() {
                    self.tab(false);
                    self.refresh();
                }
                self.focus_input()
            }
            VK_V if ctrl && !input => {
                self.focus_input();
                SendMessageW(self.edit, WM_PASTE, 0, 0);
            }
            VK_F if ctrl && GetKeyState(VK_SHIFT as i32) < 0 => self.panel(Panel::FullApp),
            VK_F if ctrl => {
                self.tab(true);
                self.refresh();
                self.focus_input();
            }
            VK_OEM_COMMA if ctrl => self.panel(Panel::Settings),
            VK_N if ctrl => self.panel(Panel::Add(self.url.clone())),
            VK_A if ctrl && !input => self.activate(Command::SelectAll),
            VK_TAB => {
                let hits = &self.layout.hits;
                let n = hits.len();
                let current = self
                    .ui
                    .keyboard
                    .as_ref()
                    .and_then(|k| hits.iter().position(|h| &h.command == k))
                    .unwrap_or(n);
                let next = if GetKeyState(VK_SHIFT as i32) < 0 {
                    (current + n) % (n + 1)
                } else {
                    (current + 1) % (n + 1)
                };
                if let Some(hit) = hits.get(next) {
                    self.ui.keyboard = Some(hit.command.clone());
                    SetFocus(self.hwnd);
                    self.render();
                } else {
                    self.focus_input();
                }
            }
            VK_RETURN if input && self.ready.is_none() => {
                if !repeated {
                    self.activate(Command::Add);
                }
            }
            VK_RETURN | VK_SPACE if !input => {
                if !repeated {
                    if let Some(cmd) = self
                        .ui
                        .keyboard
                        .clone()
                        .filter(|k| self.layout.hits.iter().any(|h| &h.command == k))
                    {
                        self.activate(cmd);
                    }
                }
            }
            VK_DELETE if !input => {
                if !repeated {
                    if !self.ui.selected.is_empty() {
                        self.activate(Command::CancelSelected);
                    } else if let Some(id) = self.ui.keyboard.as_ref().and_then(row_id) {
                        self.cancel(&[id.to_owned()]);
                        self.refresh();
                    }
                }
            }
            VK_ESCAPE => {
                if self.ready.is_some()
                    && (!self.options.query.is_empty() || !self.options.kinds.is_empty())
                {
                    self.activate(Command::Clear);
                } else if self.ready.is_some() {
                    self.activate(Command::All);
                } else {
                    SetFocus(self.hwnd);
                    self.ui.keyboard = None;
                    self.activate(Command::Deselect);
                }
            }
            VK_PRIOR | VK_NEXT => self.scroll(if key == VK_PRIOR { -300. } else { 300. }),
            VK_UP | VK_DOWN if !input => self.scroll(if key == VK_UP { -48. } else { 48. }),
            VK_HOME | VK_END if !input => self.scroll(if key == VK_HOME {
                -self.layout.max_scroll
            } else {
                self.layout.max_scroll
            }),
            _ => return false,
        }
        true
    }

    unsafe fn pump(
        &mut self,
        initially_visible: bool,
        ready: Option<&mpsc::Sender<Result<NativeWindow, String>>>,
    ) {
        let hwnd = self.hwnd;
        let (inbox, messages) = mpsc::channel();
        let handle = NativeWindow {
            hwnd: Arc::new(AtomicIsize::new(hwnd as isize)),
            inbox,
        };
        if self.callback.is_some() {
            let system = GetSystemMenu(hwnd, 0);
            AppendMenuW(system, MF_SEPARATOR, 0, null());
            AppendMenuW(
                system,
                MF_STRING,
                MENU_FULL,
                w!("Open full app\tCtrl+Shift+F"),
            );
        }
        self.preferences();
        self.tab(false);
        if initially_visible {
            self.refresh();
            ShowWindow(hwnd, SW_SHOW);
            SetFocus(hwnd);
            UpdateWindow(hwnd);
        }
        if let Some(sender) = ready {
            let _ = sender.send(Ok(handle.clone()));
        }
        let mut m = MSG::default();
        let mut notify = true;
        loop {
            if let Some(message) = DEFERRED.with_borrow_mut(|q| q.pop_front()) {
                m = MSG {
                    hwnd,
                    message,
                    ..Default::default()
                };
            } else if GetMessageW(&mut m, null_mut(), 0, 0) <= 0 {
                break;
            }
            if m.hwnd == hwnd {
                match m.message {
                    CLOSE if IN_TRAY.load(Ordering::Acquire) => {
                        // Downloads keep running; the tray icon brings the window back.
                        ShowWindow(hwnd, SW_HIDE);
                        KillTimer(hwnd, CLOCK);
                        FRAME.take();
                        continue;
                    }
                    QUIT | CLOSE => {
                        if m.message == CLOSE {
                            if let Err(error) = self.controller.try_shutdown() {
                                alert(hwnd, &error);
                                self.refresh();
                                continue;
                            }
                        } else {
                            notify = false;
                        }
                        handle.hwnd.store(0, Ordering::Release);
                        DestroyWindow(hwnd);
                        break;
                    }
                    OPEN_APP => {
                        self.panel(Panel::FullApp);
                        continue;
                    }
                    MINIMIZE_QUEUE => {
                        ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
                        KillTimer(hwnd, CLOCK);
                        continue;
                    }
                    HIDE => {
                        ShowWindow(hwnd, SW_HIDE);
                        KillTimer(hwnd, CLOCK);
                        FRAME.take();
                        continue;
                    }
                    SHOW => {
                        self.preferences();
                        ShowWindow(
                            hwnd,
                            if IsIconic(hwnd) != 0 {
                                SW_RESTORE
                            } else {
                                SW_SHOW
                            },
                        );
                        SetForegroundWindow(hwnd);
                        self.refresh();
                        continue;
                    }
                    UPDATE | RESIZE | WM_TIMER => {
                        for message in messages.try_iter() {
                            match message {
                                HostMessage::Update(version, staged) => {
                                    self.ui.offer_update(version, staged)
                                }
                                HostMessage::Notice(message) => self.notice(&message),
                            }
                        }
                        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
                            KillTimer(hwnd, CLOCK);
                        } else {
                            if m.message == UPDATE {
                                self.preferences();
                            }
                            self.refresh();
                        }
                        continue;
                    }
                    INPUT => {
                        if IsWindowVisible(hwnd) != 0 {
                            self.read_input();
                        }
                        continue;
                    }
                    WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP | WM_MOUSEMOVE => {
                        self.mouse(&m);
                        continue;
                    }
                    _ => {}
                }
            }
            if m.message == WM_MOUSEWHEEL {
                self.scroll(-((m.wParam >> 16) as i16 as f32) * 0.65);
                continue;
            }
            if m.message == WM_KEYDOWN && self.key(&m) {
                continue;
            }
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        handle.hwnd.store(0, Ordering::Release);
        if notify {
            if let Some(callback) = &self.callback {
                callback(Panel::Closed);
            }
        }
        DeleteObject(self.font);
        FRAME.take();
    }
}

fn system_dark() -> Option<bool> {
    use windows_sys::Win32::System::Registry::*;
    let mut light = 1u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut light as *mut u32).cast(),
            &mut len,
        )
    };
    (status == ERROR_SUCCESS).then_some(light == 0)
}

fn row_id(command: &Command) -> Option<&str> {
    match command {
        Command::Details(id) | Command::Select(id) | Command::Row(id, _) => Some(id),
        _ => None,
    }
}

fn selectable(item: &Download) -> bool {
    matches!(
        item.state,
        State::Queued | State::Downloading | State::Preparing | State::Paused | State::Failed
    )
}

fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}

unsafe fn create(
    instance: HINSTANCE,
    controller: Controller,
    prefs: Option<PathBuf>,
    callback: Option<Callback>,
) -> Result<View, String> {
    let hwnd = CreateWindowExW(
        0,
        CLASS,
        TITLE,
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        800,
        620,
        null_mut(),
        null_mut(),
        instance,
        null(),
    );
    if hwnd.is_null() {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let dpi = GetDpiForWindow(hwnd);
    let area = work_area(hwnd);
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: scale(dpi, 1200),
        bottom: scale(dpi, 780),
    };
    AdjustWindowRectExForDpi(&mut rect, WS_OVERLAPPEDWINDOW, 0, 0, dpi);
    let w = (rect.right - rect.left).min(area.right - area.left);
    let h = (rect.bottom - rect.top).min(area.bottom - area.top);
    SetWindowPos(
        hwnd,
        null_mut(),
        area.left + (area.right - area.left - w) / 2,
        area.top + (area.bottom - area.top - h) / 2,
        w,
        h,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    let edit = CreateWindowExW(
        0,
        w!("EDIT"),
        w!(""),
        WS_CHILD | WS_TABSTOP | ES_AUTOHSCROLL as u32,
        0,
        0,
        0,
        0,
        hwnd,
        EDIT_ID as HMENU,
        instance,
        null(),
    );
    if edit.is_null() {
        let error = std::io::Error::last_os_error();
        DestroyWindow(hwnd);
        return Err(error.to_string());
    }
    SendMessageW(edit, EM_SETLIMITTEXT, 32767, 0);
    Ok(View {
        hwnd,
        edit,
        font: null_mut(),
        dpi: 0,
        edit_pos: None,
        controller,
        callback,
        prefs,
        connections: None,
        items: vec![],
        queue: native_view::project(&[], now(), false),
        ready: None,
        options: ReadyOptions::default(),
        url: String::new(),
        layout: Layout::default(),
        ui: Ui::default(),
        down: None,
        drag: None,
        notice: None,
    })
}

fn launch(
    controller: Controller,
    prefs: Option<PathBuf>,
    initially_visible: bool,
    callback: Option<Callback>,
    ready: Option<&mpsc::Sender<Result<NativeWindow, String>>>,
) -> Result<(), String> {
    // COM, memory font, DCs, and HWNDs all belong to this thread.
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let com = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let instance = GetModuleHandleW(null());
        let icon = logo();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: icon,
            ..Default::default()
        };
        let result = if RegisterClassW(&class) == 0 {
            Err(std::io::Error::last_os_error().to_string())
        } else {
            let data = include_bytes!("draw_assets/geist-500.ttf");
            let mut count = 0;
            let font =
                AddFontMemResourceEx(data.as_ptr().cast(), data.len() as u32, null(), &mut count);
            let r = create(instance, controller, prefs, callback)
                .map(|mut view| view.pump(initially_visible, ready));
            if !font.is_null() {
                RemoveFontMemResourceEx(font);
            }
            UnregisterClassW(CLASS, instance);
            r
        };
        DestroyIcon(icon);
        if com >= 0 {
            CoUninitialize();
        }
        result
    }
}

pub fn run() {
    let result = (|| {
        let local = unsafe { folder(&FOLDERID_LocalAppData)? };
        let state = local.join("com.bododownload.client.native");
        // Builds before 0.1.8 kept their state under the previous app ID.
        let previous = local.join("com.bybodo.bododownload.native");
        if !state.exists() && previous.is_dir() {
            let _ = std::fs::rename(&previous, &state);
        }
        let prefs = state.join("native-queue.json");
        let controller = Controller::open(state, unsafe { folder(&FOLDERID_Downloads)? })?;
        launch(controller, Some(prefs), true, None, None)
    })();
    if let Err(error) = result {
        unsafe {
            alert(null_mut(), &error);
        }
    }
}

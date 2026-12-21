use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bododownload_engine::{Download, DownloadState, Engine, Error};
use serde::Serialize;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, MenuItemKind, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, Url, Wry};
use tauri_plugin_clipboard_manager::ClipboardExt;

pub(super) const ID: &str = "bododownload-tray";
const PAUSE: &str = "bododownload-tray-pause:";
const PAUSE_ALL: &str = "bododownload-tray-pause-all";
const PASTE: &str = "bododownload-tray-paste";
const OPEN: &str = "bododownload-tray-open";
const QUIT: &str = "bododownload-tray-quit";
const QUIT_APP_MENU: &str = "bododownload-app-quit";

#[derive(Default)]
struct Quitting(AtomicBool);

#[derive(Clone, Serialize)]
struct OpenAddDownload {
    url: Option<String>,
}

pub(super) fn setup(app: &AppHandle) -> tauri::Result<()> {
    app.manage(Quitting::default());
    let speed = MenuItem::new(app, "No active downloads", false, None::<&str>)?;
    let remaining = MenuItem::new(app, "Time remaining: —", false, None::<&str>)?;
    let transfers = Submenu::new(app, "Active downloads", false)?;
    let pause_all = MenuItem::with_id(app, PAUSE_ALL, "Pause all", false, None::<&str>)?;
    let paste = MenuItem::with_id(app, PASTE, "Paste link", true, None::<&str>)?;
    let open = MenuItem::with_id(app, OPEN, "Open BodoDownload", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, QUIT, "Quit BodoDownload", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let controls_separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &speed,
            &remaining,
            &separator,
            &transfers,
            &pause_all,
            &controls_separator,
            &paste,
            &open,
            &quit,
        ],
    )?;
    let mut light = light_taskbar();
    let builder = TrayIconBuilder::with_id(ID)
        .icon_templated(tray_icon(light)?)
        .tooltip("BodoDownload");
    // Windows convention: left click opens the app, right click shows the menu.
    #[cfg(windows)]
    let builder = builder
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let tauri::tray::TrayIconEvent::Click {
                button: tauri::tray::MouseButton::Left,
                button_state: tauri::tray::MouseButtonState::Up,
                ..
            } = event
            {
                super::open_main_window(tray.app_handle());
            }
        });
    builder
        .autosave_name("com.bododownload.client.tray")
        .menu(&menu)
        .on_menu_event(|app, event| match event.id.as_ref() {
            PAUSE_ALL => run_pause_all(app),
            PASTE => paste_link(app),
            OPEN => super::open_main_window(app),
            QUIT | QUIT_APP_MENU => quit_app(app),
            id => {
                if let Some(id) = id.strip_prefix(PAUSE) {
                    pause_one(app, id.to_owned());
                }
            }
        })
        .build(app)?;
    if let Err(error) = install_graceful_quit(app) {
        eprintln!("Could not update the application Quit command: {error}");
    }

    let items = MenuItems {
        speed,
        remaining,
        transfers,
        pause_all,
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut last = TrayStatus::default();
        let mut ticks = tokio::time::interval(Duration::from_secs(1));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut tick = 0u32;
        loop {
            ticks.tick().await;
            tick = tick.wrapping_add(1);
            // Follow the taskbar when Windows switches between light and dark.
            if tick % 5 == 0 && light_taskbar() != light {
                light = !light;
                if let Some(tray) = app.tray_by_id(ID) {
                    let icon = tray_icon(light);
                    if let Err(error) = icon.and_then(|icon| tray.set_icon_templated(Some(icon))) {
                        eprintln!("Could not update the tray icon: {error}");
                    }
                }
            }
            let status = TrayStatus::from_downloads(app.state::<Engine>().active_transfers());
            if let Err(error) = items.update(&app, &last, &status) {
                eprintln!("Could not refresh the menu bar: {error}");
                break;
            }
            last = status;
        }
    });
    Ok(())
}

/// macOS recolours the black template for its menu bar. Windows draws the icon as it is, so a
/// dark taskbar gets the white octopus.
fn tray_icon(light_taskbar: bool) -> tauri::Result<Image<'static>> {
    Image::from_bytes(if light_taskbar {
        include_bytes!("../../../icons/tray-template.png")
    } else {
        include_bytes!("../../../icons/tray-white.png")
    })
}

#[cfg(target_os = "macos")]
fn light_taskbar() -> bool {
    true
}

#[cfg(windows)]
fn light_taskbar() -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    // The taskbar follows the system theme, not the apps theme. Windows 11 starts dark.
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_value::<u32, _>("SystemUsesLightTheme"))
        .is_ok_and(|value| value == 1)
}

fn install_graceful_quit(app: &AppHandle) -> tauri::Result<()> {
    let Some(menu) = app.menu() else {
        return Ok(());
    };
    let Some(MenuItemKind::Submenu(app_menu)) = menu.items()?.into_iter().next() else {
        return Ok(());
    };
    // Tauri's default application submenu ends with AppKit's Quit item. Use a
    // Tauri menu action for Cmd+Q so it can let the engine finish checkpointing.
    let Some((index, item @ MenuItemKind::Predefined(_))) =
        app_menu.items()?.into_iter().enumerate().last()
    else {
        return Ok(());
    };
    let quit = MenuItem::with_id(app, QUIT_APP_MENU, "Quit BodoDownload", true, Some("Cmd+Q"))?;
    app_menu.insert(&quit, index)?;
    app_menu.remove(&item)
}

fn paste_link(app: &AppHandle) {
    let url = app
        .clipboard()
        .read_text()
        .ok()
        .and_then(|text| clipboard_url(&text));
    // On Windows the queue is a native window; its Add panel lives in the full app.
    #[cfg(windows)]
    if let Some(url) = url.clone() {
        super::native_queue::present(app, super::native_queue::Request::Add(url));
        return;
    }
    super::open_main_window(app);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.emit("open-add-download", OpenAddDownload { url });
    }
}

fn clipboard_url(text: &str) -> Option<String> {
    let mut url = Url::parse(text.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.set_fragment(None);
    Some(url.into())
}

fn pause_one(app: &AppHandle, id: String) {
    let engine = app.state::<Engine>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(error) = engine.pause(&id) {
            if !matches!(error, Error::InvalidState(_) | Error::NotFound) {
                eprintln!("Could not pause the download: {error}");
            }
        }
    });
}

fn run_pause_all(app: &AppHandle) {
    let engine = app.state::<Engine>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        for item in engine.list() {
            if matches!(
                item.state,
                DownloadState::Queued | DownloadState::Preparing | DownloadState::Downloading
            ) {
                if let Err(error) = engine.pause(&item.id) {
                    if !matches!(error, Error::InvalidState(_) | Error::NotFound) {
                        eprintln!("Could not pause a download: {error}");
                    }
                }
            }
        }
    });
}

fn quit_app(app: &AppHandle) {
    if app.state::<Quitting>().0.swap(true, Ordering::AcqRel) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let engine = app.state::<Engine>().inner().clone();
        engine.suspend_dispatch();
        let checkpoint = tauri::async_runtime::spawn_blocking({
            let engine = engine.clone();
            move || engine.checkpoint_before_exit()
        })
        .await;
        if let Ok(Ok(ids)) = checkpoint {
            if checkpoint_finished(&engine, &ids).await {
                app.exit(0);
                return;
            }
        }
        engine.resume_dispatch();
        app.state::<Quitting>().0.store(false, Ordering::Release);
        super::open_main_window(&app);
        eprintln!("BodoDownload stayed open because it could not stop all downloads safely.");
    });
}

async fn checkpoint_finished(engine: &Engine, ids: &[String]) -> bool {
    let finished = async {
        while engine.has_running_transfers() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(15), finished)
        .await
        .is_ok()
        && ids.iter().all(|id| match engine.download(id) {
            Ok(download) => {
                matches!(
                    download.state,
                    DownloadState::Completed | DownloadState::Canceled | DownloadState::Paused
                ) && download.error.is_none()
            }
            Err(Error::NotFound | Error::Removing) => true,
            Err(_) => false,
        })
}

struct MenuItems {
    speed: MenuItem<Wry>,
    remaining: MenuItem<Wry>,
    transfers: Submenu<Wry>,
    pause_all: MenuItem<Wry>,
}

impl MenuItems {
    fn update(&self, app: &AppHandle, old: &TrayStatus, new: &TrayStatus) -> tauri::Result<()> {
        if old.speed != new.speed {
            self.speed.set_text(&new.speed)?;
        }
        if old.remaining != new.remaining {
            self.remaining.set_text(&new.remaining)?;
        }
        if old.transfers != new.transfers {
            for item in self.transfers.items()? {
                self.transfers.remove(&item)?;
            }
            for download in &new.transfers {
                self.transfers.append(&MenuItem::with_id(
                    app,
                    format!("{PAUSE}{}", download.id),
                    &download.label,
                    download.can_pause,
                    None::<&str>,
                )?)?;
            }
            self.transfers.set_enabled(!new.transfers.is_empty())?;
            self.pause_all
                .set_enabled(new.transfers.iter().any(|download| download.can_pause))?;
        }
        Ok(())
    }
}

#[derive(PartialEq, Eq)]
struct MenuTransfer {
    id: String,
    label: String,
    can_pause: bool,
}

struct TrayStatus {
    speed: String,
    remaining: String,
    transfers: Vec<MenuTransfer>,
}

impl Default for TrayStatus {
    fn default() -> Self {
        Self {
            speed: "No active downloads".into(),
            remaining: "Time remaining: —".into(),
            transfers: Vec::new(),
        }
    }
}

impl TrayStatus {
    fn from_downloads(downloads: Vec<Download>) -> Self {
        if downloads.is_empty() {
            return Self::default();
        }
        let bytes_per_second = downloads
            .iter()
            .fold(0_u64, |total, item| total.saturating_add(item.speed_bps));
        let remaining = downloads.iter().try_fold(0, |longest, item| {
            let remaining = item.total_bytes?.saturating_sub(item.bytes_written);
            (item.speed_bps > 0).then(|| longest.max(remaining.div_ceil(item.speed_bps)))
        });
        let transfers = downloads
            .into_iter()
            .map(|download| {
                let name = download.file_name.replace('&', "&&");
                let (label, can_pause) = match download.state {
                    DownloadState::Pausing => (format!("Pausing {name}"), false),
                    DownloadState::Finalizing => (format!("Finishing {name}"), false),
                    _ => (format!("Pause {name}"), true),
                };
                MenuTransfer {
                    id: download.id,
                    label,
                    can_pause,
                }
            })
            .collect();
        Self {
            speed: format!("Speed: {}", format_speed(bytes_per_second)),
            remaining: format!(
                "Time remaining: {}",
                remaining.map_or_else(|| "Estimating…".to_owned(), format_remaining)
            ),
            transfers,
        }
    }
}

fn format_speed(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB/s", bytes as f64 / 1_000_000_000.0)
    } else if bytes >= 1_000_000 {
        format!("{:.1} MB/s", bytes as f64 / 1_000_000.0)
    } else if bytes >= 1_000 {
        format!("{:.1} KB/s", bytes as f64 / 1_000.0)
    } else {
        format!("{bytes} B/s")
    }
}

fn format_remaining(seconds: u64) -> String {
    match seconds {
        0..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m {}s", seconds / 60, seconds % 60),
        _ => format!("{}h {}m", seconds / 3600, (seconds % 3600) / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_accepts_uncredentialed_http_clipboard_links() {
        assert_eq!(
            clipboard_url(" https://example.com/report.zip?token=valid#fragment ").as_deref(),
            Some("https://example.com/report.zip?token=valid")
        );
        assert!(clipboard_url("file:///tmp/report.zip").is_none());
        assert!(clipboard_url("https://user:pass@example.com/report.zip").is_none());
    }
}

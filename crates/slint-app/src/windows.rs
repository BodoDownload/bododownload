use crate::{projection, App, Session};
use bododownload_engine::Engine;
use slint::ComponentHandle;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu},
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

struct Tray {
    _icon: TrayIcon,
    speed: MenuItem,
    remaining: MenuItem,
    pause: MenuItem,
    transfers: Submenu,
    rows: Vec<(String, String, bool)>,
}
thread_local! {static TRAY:std::cell::RefCell<Option<Tray>>=const {std::cell::RefCell::new(None)};}

pub fn installed() -> bool {
    TRAY.with_borrow(Option::is_some)
}

pub fn connect(app: &App, engine: &Engine) -> Result<(), Box<dyn std::error::Error>> {
    let speed = MenuItem::new("No active downloads", false, None);
    let remaining = MenuItem::new("Time remaining: —", false, None);
    let pause = MenuItem::with_id("pause-all", "Pause all", false, None);
    let transfers = Submenu::new("Transfers", false);
    let menu = Menu::with_items(&[
        &speed,
        &remaining,
        &PredefinedMenuItem::separator(),
        &transfers,
        &pause,
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id("paste", "Paste link", true, None),
        &MenuItem::with_id("open", "Open BodoDownload", true, None),
        &MenuItem::with_id("quit", "Quit BodoDownload", true, None),
    ])?;
    let icon = Icon::from_resource(32512, Some((32, 32)))
        .or_else(|_| Icon::from_resource(1, Some((32, 32))))?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        // Windows convention: left click opens the app, right click shows the menu.
        .with_menu_on_left_click(false)
        .with_tooltip("BodoDownload")
        .with_icon(icon)
        .build()?;
    let weak = app.as_weak();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            let _ = weak.upgrade_in_event_loop(|app| crate::platform::present(&app));
        }
    }));
    let weak = app.as_weak();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        let id = event.id().0.clone();
        let _ = weak.upgrade_in_event_loop(move |app| {
            let s = app.global::<Session>();
            match id.as_str() {
                "quit" => {
                    s.invoke_request_quit();
                }
                "open" | "paste" => {
                    crate::platform::present(&app);
                    // No form can open behind the update prompt. Leave the paste field alone.
                    let blocked = s.get_opened() || s.get_busy() || s.get_release_modal();
                    if id == "paste" && !blocked {
                        s.invoke_options();
                        app.invoke_paste_link();
                    }
                }
                "pause-all" => s.invoke_act(crate::ActionId::PauseAll, "".into()),
                _ => {
                    if let Some(job) = id.strip_prefix("pause:") {
                        s.invoke_act(crate::ActionId::Pause, job.into())
                    }
                }
            }
        });
    })));
    TRAY.set(Some(Tray {
        _icon: tray,
        speed,
        remaining,
        pause,
        transfers,
        rows: Vec::new(),
    }));
    refresh(engine);
    Ok(())
}

pub fn refresh(engine: &Engine) {
    TRAY.with_borrow_mut(|slot| {
        let Some(tray) = slot else { return };
        let rows = engine.active_transfers();
        let speed = rows
            .iter()
            .fold(0u64, |sum, d| sum.saturating_add(d.speed_bps));
        let remaining = rows.iter().try_fold(0u64, |seconds, d| {
            let left = d.total_bytes?.saturating_sub(d.bytes_written);
            Some(seconds.max(left.checked_div(d.speed_bps)?))
        });
        let rate = if rows.is_empty() {
            "No active downloads".into()
        } else {
            format!("Speed: {}/s", projection::units(speed))
        };
        let eta = if rows.is_empty() {
            "—".into()
        } else {
            remaining
                .map(|t| format!("{}m {}s", t / 60, t % 60))
                .unwrap_or_else(|| "Estimating…".into())
        };
        tray.speed.set_text(rate);
        tray.remaining.set_text(format!("Time remaining: {eta}"));
        let entries: Vec<_> = rows
            .iter()
            .map(|d| {
                (
                    d.id.clone(),
                    d.file_name.clone(),
                    crate::queue::actions::pausable(d),
                )
            })
            .collect();
        if entries == tray.rows {
            return;
        }
        tray.transfers.set_enabled(!entries.is_empty());
        tray.pause.set_enabled(entries.iter().any(|r| r.2));
        for i in (0..tray.rows.len()).rev() {
            tray.transfers.remove_at(i);
        }
        for (id, name, enabled) in &entries {
            let _ = tray.transfers.append(&MenuItem::with_id(
                format!("pause:{id}"),
                format!("Pause {}", name.replace('&', "&&")),
                *enabled,
                None,
            ));
        }
        tray.rows = entries;
    });
}

use crate::{platform, projection, App, Pending, Session};
use bododownload_engine::{AddRequest, Engine};
use slint::{ComponentHandle, Model};
use std::{cell::RefCell, time::Duration};

pub(crate) fn valid(link: &str) -> bool {
    url::Url::parse(link).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

fn update_pending(s: &Session, rows: Vec<Pending>) {
    crate::models::update(
        s.get_pending(),
        rows,
        |a, b| a.id == b.id,
        |m| s.set_pending(m),
    );
}

fn add(app: &App, engine: Engine, id: String, url: String) {
    let s = app.global::<Session>();
    if !valid(&url) {
        s.invoke_act("error".into(), "Paste an HTTP or HTTPS link.".into());
        return;
    }
    let host = url::Url::parse(&url)
        .ok()
        .and_then(|u| u.host_str().map(String::from))
        .unwrap_or_default();
    let row = Pending {
        id: id.as_str().into(),
        url: url.as_str().into(),
        host: host.into(),
        error: "".into(),
    };
    let mut rows: Vec<_> = s
        .get_pending()
        .iter()
        .filter(|p| p.id != id.as_str())
        .collect();
    rows.insert(0, row);
    update_pending(&s, rows);
    if s.get_link().trim() == url {
        s.set_link("".into());
    }
    let directory = s.get_default_dir().to_string();
    let connections = Some(s.get_connections().clamp(1, 64) as usize);
    let weak = app.as_weak();
    tokio::spawn(async move {
        let file_name = engine.probe_link(&url).await.ok().map(|p| p.file_name);
        let result = engine
            .add(AddRequest {
                url,
                directory,
                file_name,
                connections,
            })
            .await;
        let _ = weak.upgrade_in_event_loop(move |app| {
            let s = app.global::<Session>();
            let rows: Vec<_> = s
                .get_pending()
                .iter()
                .filter_map(|mut row| {
                    if row.id == id.as_str() {
                        match &result {
                            Ok(_) => return None,
                            Err(e) => row.error = e.to_string().into(),
                        }
                    }
                    Some(row)
                })
                .collect();
            update_pending(&s, rows);
            s.invoke_act("refresh".into(), "".into());
        });
    });
}
pub fn connect(app: &App, engine: Engine) {
    let s = app.global::<Session>();
    let weak = app.as_weak();
    let worker = engine.clone();
    s.on_pending_action(move |cmd, id| {
        let Some(app) = weak.upgrade() else { return };
        let s = app.global::<Session>();
        if cmd == "add" {
            if platform::MOBILE {
                app.invoke_focus_queue();
            }
            add(
                &app,
                worker.clone(),
                uuid::Uuid::new_v4().to_string(),
                s.get_link().trim().into(),
            );
        } else if let Some(p) = s
            .get_pending()
            .iter()
            .find(|p| p.id == id && !p.error.is_empty())
        {
            if cmd == "retry" {
                add(&app, worker.clone(), id.to_string(), p.url.to_string());
            } else {
                let rows: Vec<_> = s.get_pending().iter().filter(|r| r.id != id).collect();
                update_pending(&s, rows);
            }
        }
    });
    let weak = app.as_weak();
    let task = RefCell::new(None::<tokio::task::JoinHandle<()>>);
    s.on_check_link(move || {
        if let Some(handle) = task.borrow_mut().take() {
            handle.abort();
        }
        let Some(app) = weak.upgrade() else { return };
        let s = app.global::<Session>();
        s.set_preview_name("".into());
        s.set_preview_note("".into());
        s.set_probed_link("".into());
        let link = s.get_link().trim().to_string();
        if !s.get_opened()
            || s.get_panel() != "New download"
            || !s.get_offer_id().is_empty()
            || !s.get_target().is_empty()
            || !valid(&link)
        {
            return;
        }
        s.set_preview_note("Checking link…".into());
        let ui = app.as_weak();
        let worker = engine.clone();
        let job = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(320)).await;
            let result = worker.probe_link(&link).await;
            let _ = ui.upgrade_in_event_loop(move |app| {
                let s = app.global::<Session>();
                if !s.get_opened()
                    || s.get_panel() != "New download"
                    || s.get_link().trim() != link
                    || !s.get_target().is_empty()
                    || !s.get_offer_id().is_empty()
                {
                    return;
                }
                match result {
                    Ok(probe) => {
                        s.set_probed_link(link.into());
                        s.set_preview_kind(projection::kind(&probe.file_name).into());
                        s.set_preview_name(probe.file_name.into());
                        let size = probe
                            .total_bytes
                            .map(projection::units)
                            .unwrap_or("Size unknown".into());
                        s.set_preview_note(
                            format!(
                                "{size} · {}",
                                if probe.resumable {
                                    "Can resume"
                                } else {
                                    "Restarts if paused"
                                }
                            )
                            .into(),
                        );
                    }
                    Err(e) => s.set_preview_note(e.to_string().into()),
                }
            });
        });
        *task.borrow_mut() = Some(job);
    });
}

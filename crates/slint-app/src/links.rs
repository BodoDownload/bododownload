pub(crate) mod review;
mod submit;
use crate::{platform, projection, App, PanelId, Pending, Session};
use bododownload_engine::{AddRequest, Engine};
use slint::{ComponentHandle, Model};
use std::{cell::RefCell, time::Duration};

pub(crate) fn valid(link: &str) -> bool {
    !link.contains(char::is_whitespace)
        && url::Url::parse(link).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
        })
}

/// Ask the origin for its preferred file name only when transfers may run.
pub(crate) async fn probe_name(engine: &Engine, link: &str) -> Option<String> {
    if engine.settings().queue_held || engine.waiting_reason().is_some() {
        return None;
    }
    let mut probe = std::pin::pin!(engine.probe_link(link));
    // Quit waits for links that are being added, but not for a slow server.
    while !engine.dispatch_suspended() {
        if let Ok(result) = tokio::time::timeout(Duration::from_millis(100), probe.as_mut()).await {
            return result.ok().map(|p| p.file_name);
        }
    }
    None
}

pub(crate) fn checksum(s: &Session) -> Result<Option<[u8; 32]>, &'static str> {
    let value = s.get_checksum();
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    bododownload_engine::parse_sha256(value)
        .map(Some)
        .map_err(|_| "SHA-256 must contain 64 hexadecimal digits.")
}

// Each pending row keeps the user's destination choice, even if the form is
// closed or another batch is started before a retry.
pub(crate) async fn import(
    engine: &Engine,
    request: AddRequest,
    exact: bool,
    length: Option<u64>,
    batch: Option<&str>,
    copy: bool,
) -> bododownload_engine::Result<bododownload_engine::Download> {
    if exact {
        engine
            .import_to_directory(request, length, batch, copy)
            .await
    } else {
        engine.import(request, length, batch, copy).await
    }
}

fn update_pending(s: &Session, rows: Vec<Pending>) {
    crate::models::update(
        s.get_pending(),
        rows,
        |a, b| a.id == b.id,
        |m| s.set_pending(m),
    );
}

// Review is performed before starting any probes. At most four outstanding
// probes per paste, committed in paste order regardless of server latency.
fn enqueue(
    app: &App,
    engine: Engine,
    urls: Vec<(String, bool)>,
    form: bool,
    retry: Option<Pending>,
) {
    let s = app.global::<Session>();
    let directory = retry
        .as_ref()
        .map(|p| p.directory.clone())
        .unwrap_or_else(|| {
            if form && !platform::MOBILE {
                s.get_destination()
            } else {
                s.get_default_dir()
            }
        });
    let exact = retry.as_ref().map_or_else(
        || form && !platform::MOBILE && s.get_exact_folder(),
        |pending| pending.exact,
    );
    let connections = retry.as_ref().map(|p| p.streams).unwrap_or_else(|| {
        if form && s.get_custom_streams() {
            s.get_streams()
        } else {
            0
        }
    });
    let batch = retry
        .as_ref()
        .map(|p| p.batch.to_string())
        .unwrap_or_else(|| {
            if urls.len() > 1 {
                uuid::Uuid::new_v4().to_string()
            } else {
                String::new()
            }
        });
    let mut rows = Vec::new();
    let mut work = std::collections::VecDeque::new();
    for (url, allow_copy) in urls {
        let Ok(mut uri) = url::Url::parse(&url) else {
            continue;
        };
        uri.set_fragment(None);
        let id = retry
            .as_ref()
            .map(|p| p.id.to_string())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        rows.push(Pending {
            id: id.as_str().into(),
            url: uri.as_str().into(),
            host: uri.host_str().unwrap_or_default().into(),
            error: "".into(),
            directory: directory.clone(),
            exact,
            streams: connections,
            batch: batch.as_str().into(),
            allow_copy,
        });
        work.push_back((id, uri.to_string(), allow_copy));
    }
    if work.is_empty() {
        return;
    }
    rows.extend(
        s.get_pending()
            .iter()
            .filter(|p| !retry.as_ref().is_some_and(|r| r.id == p.id)),
    );
    update_pending(&s, rows);
    if retry.is_none() {
        s.set_link("".into());
    }
    let weak = app.as_weak();
    tokio::spawn(async move {
        let mut probes = std::collections::VecDeque::new();
        loop {
            while probes.len() < 4 {
                let Some((id, url, copy)) = work.pop_front() else {
                    break;
                };
                let worker = engine.clone();
                let link = url.clone();
                probes.push_back((
                    id,
                    url,
                    copy,
                    tokio::spawn(async move { probe_name(&worker, &link).await }),
                ));
            }
            let Some((id, url, copy, probe)) = probes.pop_front() else {
                break;
            };
            let file_name = probe.await.unwrap_or_default();
            let result = import(
                &engine,
                AddRequest {
                    url,
                    directory: directory.to_string(),
                    file_name,
                    connections: (connections > 0).then_some(connections as usize),
                },
                exact,
                None,
                (!batch.is_empty()).then_some(batch.as_str()),
                copy,
            )
            .await;
            let _ = weak.upgrade_in_event_loop(move |app| {
                let s = app.global::<Session>();
                let rows = s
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
                s.invoke_act(crate::ActionId::Refresh, "".into());
            });
        }
    });
}
pub fn connect(app: &App, engine: Engine) {
    let s = app.global::<Session>();
    projection::connect_folders(&s);
    let weak = app.as_weak();
    let worker = engine.clone();
    s.on_submit(move || {
        if let Some(app) = weak.upgrade() {
            submit::submit(&app, worker.clone(), None);
        }
    });
    let weak = app.as_weak();
    let worker = engine.clone();
    s.on_several_links(|text| {
        text.trim().contains(char::is_whitespace)
            && review::parse(&text).is_ok_and(|links| links.len() > 1)
    });
    s.on_pending_action(move |cmd, id| {
        let Some(app) = weak.upgrade() else { return };
        let s = app.global::<Session>();
        if cmd == crate::PendingAction::Add {
            if platform::MOBILE {
                app.invoke_focus_queue();
            }
            if let Some(url) = review::prepare(&app, &worker, false) {
                enqueue(&app, worker.clone(), vec![(url.into(), false)], false, None);
            }
        } else if let Some(p) = s
            .get_pending()
            .iter()
            .find(|p| p.id == id && !p.error.is_empty())
        {
            if cmd == crate::PendingAction::Retry {
                enqueue(
                    &app,
                    worker.clone(),
                    vec![(p.url.to_string(), p.allow_copy)],
                    false,
                    Some(p),
                );
            } else {
                let rows: Vec<_> = s.get_pending().iter().filter(|r| r.id != id).collect();
                update_pending(&s, rows);
            }
        }
    });
    let weak = app.as_weak();
    let task = RefCell::new(None::<tokio::task::JoinHandle<()>>);
    s.on_check_link(move |composing| {
        if let Some(handle) = task.borrow_mut().take() {
            handle.abort();
        }
        let Some(app) = weak.upgrade() else { return };
        let s = app.global::<Session>();
        s.set_preview_name("".into());
        s.set_preview_note("".into());
        s.set_probed_link("".into());
        let link = s.get_link().trim().to_string();
        if composing
            || !s.get_opened()
            || s.get_panel() != PanelId::NewDownload
            || !s.get_offer_id().is_empty()
            || !s.get_target().is_empty()
            || !valid(&link)
            || engine.waiting_reason().is_some()
        {
            return;
        }
        s.set_preview_note("Checking link…".into());
        let ui = app.as_weak();
        let worker = engine.clone();
        let job = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(320)).await;
            if worker.existing(&link).is_some() || worker.waiting_reason().is_some() {
                let _ = ui.upgrade_in_event_loop(move |app| {
                    let s = app.global::<Session>();
                    if s.get_link().trim() == link {
                        s.set_preview_note("".into());
                    }
                });
                return;
            }
            let result = worker.probe_link(&link).await;
            let _ = ui.upgrade_in_event_loop(move |app| {
                let s = app.global::<Session>();
                if !s.get_opened()
                    || s.get_panel() != PanelId::NewDownload
                    || s.get_link().trim() != link
                    || !s.get_target().is_empty()
                    || !s.get_offer_id().is_empty()
                {
                    return;
                }
                match result {
                    Ok(probe) => {
                        s.set_probed_link(link.as_str().into());
                        s.set_preview_kind(projection::kind(&probe.file_name).into());
                        s.set_preview_name(probe.file_name.into());
                        let size = probe
                            .total_bytes
                            .map(projection::units)
                            .unwrap_or("Size unknown".into());
                        s.set_preview_note(
                            format!(
                                "{size} · {}",
                                if probe.resumable && !worker.uses_background_for_link(&link) {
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

//! Validate form submissions before handing them to the engine or another device.
use crate::{platform, App, PanelId, Session};
use bododownload_engine::{AddRequest, Download, Engine, Error};
use slint::ComponentHandle;
use std::time::{Duration, Instant};

pub(super) fn submit(app: &App, engine: Engine, copy: Option<&url::Url>) {
    let s = app.global::<Session>();
    if s.get_busy() {
        return;
    }
    // On Android, focus-out commits the composing span into the text binding.
    // Read both the URL and the optional file name after that event.
    if platform::MOBILE {
        app.invoke_focus_queue();
    }
    let replacing = s.get_opened() && s.get_panel() == PanelId::FreshLink;
    let link = if replacing {
        s.get_replacement_link()
    } else {
        s.get_link()
    };
    if link.trim().is_empty() {
        s.invoke_act(
            crate::ActionId::Notify,
            "Paste an HTTP or HTTPS link.".into(),
        );
        return;
    }
    let checksum = if replacing || !s.get_opened() || s.get_panel() != PanelId::NewDownload {
        None
    } else {
        match super::checksum(&s) {
            Ok(value) => value,
            Err(message) => {
                s.invoke_act(crate::ActionId::Notify, message.into());
                return;
            }
        }
    };
    if checksum.is_some() && (!s.get_target().is_empty() || link.split_whitespace().count() > 1) {
        s.invoke_act(
            crate::ActionId::Notify,
            "Use SHA-256 with one local download.".into(),
        );
        return;
    }
    let allow_copy = copy.is_some();
    let url = if let Some(url) = copy {
        url.to_string()
    } else if replacing || !s.get_target().is_empty() {
        link.trim().to_string()
    } else {
        let Some(url) = super::review::prepare(app, &engine, true) else {
            return;
        };
        url.into()
    };
    let exact = !platform::MOBILE && s.get_exact_folder();
    let id = s.get_detail().id.to_string();
    let filename = if s.get_filename().trim().is_empty()
        && s.get_probed_link().as_str() == s.get_link().trim()
    {
        s.get_preview_name()
    } else {
        s.get_filename()
    };
    let mut req = AddRequest {
        url,
        directory: if platform::MOBILE {
            s.get_default_dir()
        } else {
            s.get_destination()
        }
        .to_string(),
        file_name: (!filename.trim().is_empty()).then(|| filename.trim().to_string()),
        connections: s.get_custom_streams().then(|| s.get_streams() as usize),
    };
    let panel = s.get_panel();
    let dialog = s.get_opened();
    if !super::valid(&req.url) {
        s.invoke_act(
            crate::ActionId::Notify,
            "Paste an HTTP or HTTPS link.".into(),
        );
        return;
    }
    if dialog && !replacing && !s.get_target().is_empty() {
        s.invoke_network(crate::NetworkAction::Send, s.get_target());
        return;
    }
    s.set_busy(true);
    let weak = app.as_weak();
    tokio::spawn(async move {
        let result = if replacing {
            replace(&engine, &id, &req.url).await
        } else {
            if req.file_name.is_none() {
                req.file_name = super::probe_name(&engine, &req.url).await;
            }
            if let Some(digest) = checksum {
                engine
                    .import_verified(req, None, exact, allow_copy, digest)
                    .await
            } else {
                super::import(&engine, req, exact, None, None, allow_copy).await
            }
        };
        let _ = weak.upgrade_in_event_loop(move |app| {
            let s = app.global::<Session>();
            s.set_busy(false);
            match result {
                Ok(_) => {
                    if !replacing && s.get_link() == link {
                        s.set_link("".into());
                    }
                    if dialog && s.get_panel() == panel {
                        s.invoke_dismiss();
                    }
                    s.invoke_tab(false);
                }
                Err(e) => s.invoke_act(crate::ActionId::Notify, e.to_string().into()),
            }
        });
    });
}

/// The sheet can open while the download is still saving its progress.
async fn replace(engine: &Engine, id: &str, url: &str) -> bododownload_engine::Result<Download> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match engine.replace_link(id, url).await {
            Err(Error::StillStopping) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            result => return result,
        }
    }
}

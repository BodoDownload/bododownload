//! A separate Slint window keeps a browser request out of the main queue's
//! navigation, selection and unsent URL. The main window owns it while open.
use crate::{
    browser_host::Delivery,
    incoming::desktop::{acknowledge_transfer, Inbox},
    projection, App, Flow, Session,
};
use bododownload_engine::{AddRequest, Engine};
use slint::{CloseRequestResponse, ComponentHandle, LogicalSize};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

pub fn create(main: &App, engine: Engine, inbox: Arc<Inbox>) -> Result<App, slint::PlatformError> {
    let card = App::new()?;
    let s = card.global::<Session>();
    s.set_compact(true);
    projection::connect_folders(&s);
    let weak = card.as_weak();
    card.window().on_close_requested(move || {
        if let Some(card) = weak.upgrade() {
            card.global::<Session>()
                .invoke_browser(crate::BrowserAction::Close);
        }
        CloseRequestResponse::KeepWindowShown
    });
    let weak = card.as_weak();
    let owner = main.as_weak();
    s.on_browser(move |cmd| {
        let (Some(card), Some(main)) = (weak.upgrade(), owner.upgrade()) else {
            return;
        };
        let s = card.global::<Session>();
        if s.get_busy() {
            return;
        }
        match cmd {
            crate::BrowserAction::Cancel | crate::BrowserAction::Close => {
                if cmd == crate::BrowserAction::Close {
                    inbox.close_window();
                } else if let Some(offer) = inbox.claim(&s.get_offer_id()) {
                    let _ = offer.finish(Delivery::Cancelled);
                }
                s.set_offer_id("".into());
                main.global::<Session>()
                    .invoke_browser(crate::BrowserAction::Poll);
            }
            crate::BrowserAction::Accept | crate::BrowserAction::Copy
                if !s.get_offer_id().is_empty() =>
            {
                if cmd == crate::BrowserAction::Accept
                    && crate::links::review::browser(&main, &card, &engine)
                {
                    return;
                }
                accept(
                    &main,
                    &card,
                    engine.clone(),
                    inbox.clone(),
                    cmd == crate::BrowserAction::Copy,
                )
            }
            crate::BrowserAction::Expand => {
                s.set_more_options(!s.get_more_options());
                resize(&card);
            }
            crate::BrowserAction::Browse => {
                s.set_busy(true);
                crate::platform::pick_folder(&card, &s.get_destination(), |card, dir| {
                    let s = card.global::<Session>();
                    s.set_busy(false);
                    match dir {
                        Ok(Some(dir)) => {
                            s.set_destination(dir.to_string_lossy().into_owned().into());
                            s.set_exact_folder(true);
                        }
                        Ok(None) => (),
                        Err(error) => s.invoke_announce(error.into(), false),
                    }
                });
            }
            _ => (),
        }
    });
    Ok(card)
}

fn resize(card: &App) {
    let s = card.global::<Session>();
    card.window().set_size(LogicalSize::new(
        420.,
        if s.get_more_options() {
            projection::EXPANDED_OFFER_HEIGHT as f32
        } else {
            330.
        },
    ));
}

fn countdown(s: &Session) {
    if let Ok(expires) = s.get_deadline().parse::<u64>() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        s.set_browser_seconds(expires.saturating_sub(now).div_ceil(1000).min(3600) as i32);
    }
}

pub fn present(main: &App, card: &App, inbox: &Inbox) {
    let s = card.global::<Session>();
    if s.get_busy() {
        return;
    }
    let owner = main.global::<Session>();
    if !s.get_offer_id().is_empty() && inbox.is_active(&s.get_offer_id()) {
        countdown(&s);
        return;
    }
    s.invoke_cancel_setting();
    s.set_offer_id("".into());
    if let Some(offer) = inbox.next() {
        let theme = card.global::<Flow>();
        theme.set_appearance(main.global::<Flow>().get_appearance());
        theme.set_choice(main.global::<Flow>().get_choice());
        theme.set_reduced(main.global::<Flow>().get_reduced());
        s.invoke_clear_notice();
        s.set_more_options(false);
        s.set_destination(owner.get_default_dir());
        s.set_exact_folder(false);
        s.set_streams(owner.get_connections());
        s.set_custom_streams(false);
        s.set_offer_id(offer.offer_id.unwrap_or_default().into());
        s.set_offer_url(offer.url.into());
        let name = offer.file_name.unwrap_or_default();
        let preview = if name.trim().is_empty() {
            bododownload_engine::suggested_filename(&s.get_offer_url()).unwrap_or_default()
        } else {
            name.clone()
        };
        s.set_preview_kind(projection::kind(&preview).into());
        s.set_preview_name(preview.into());
        s.set_filename(name.into());
        s.set_checksum("".into());
        s.set_from_browser(offer.captured);
        s.set_offer_size(
            offer
                .total_bytes
                .map(projection::units)
                .unwrap_or_else(|| "Size unknown".into())
                .into(),
        );
        s.set_deadline(
            offer
                .expires_at_ms
                .map(|t| t.to_string())
                .unwrap_or_default()
                .into(),
        );
        countdown(&s);
        resize(card);
        owner.set_browser_pending(true);
        #[cfg(target_os = "macos")]
        crate::macos::show(card);
        #[cfg(not(target_os = "macos"))]
        if crate::lifecycle::open(card).is_ok() {
            crate::platform::present(card);
        } else {
            inbox.decline_all(false);
        }
    } else {
        owner.set_browser_pending(false);
        let _ = card.hide();
        s.set_filename("".into());
        s.set_offer_url("".into());
        s.set_preview_name("".into());
    }
}

fn accept(main: &App, card: &App, engine: Engine, inbox: Arc<Inbox>, allow_copy: bool) {
    let s = card.global::<Session>();
    let digest = match crate::links::checksum(&s) {
        Ok(value) => value,
        Err(message) => {
            s.invoke_announce(message.into(), false);
            return;
        }
    };
    let id = s.get_offer_id().to_string();
    let exact = s.get_exact_folder();
    let req = AddRequest {
        url: String::new(),
        directory: s.get_destination().to_string(),
        file_name: (!s.get_filename().trim().is_empty())
            .then(|| s.get_filename().trim().to_string()),
        connections: s.get_custom_streams().then(|| s.get_streams() as usize),
    };
    let weak = card.as_weak();
    let owner = main.as_weak();
    s.set_busy(true);
    main.global::<Session>().set_accepting(true);
    tokio::spawn(async move {
        let _admission = inbox.admission.lock().await;
        let result = if let Some(offer) = inbox.claim(&id) {
            let mut req = AddRequest {
                url: offer.url.clone(),
                ..req
            };
            // A captured download already has a file name. A context menu
            // offer may have only a URL. Reserve time for browser fallback.
            if req.file_name.is_none() {
                req.file_name = offer.file_name.clone().filter(|n| !n.trim().is_empty());
            }
            if req.file_name.is_none() {
                use std::time::Duration;
                let budget = offer
                    .remaining()
                    .saturating_sub(Duration::from_secs(2))
                    .min(Duration::from_secs(3));
                if !budget.is_zero() {
                    req.file_name =
                        tokio::time::timeout(budget, crate::links::probe_name(&engine, &req.url))
                            .await
                            .unwrap_or_default();
                }
            }
            if !offer.is_live() {
                let _ = offer.finish(Delivery::Declined);
                Ok(None)
            } else {
                let admission = if let Some(digest) = digest {
                    engine
                        .import_verified(req, offer.total_bytes, exact, allow_copy, digest)
                        .await
                } else if offer.captured {
                    engine
                        .import_captured(req, offer.total_bytes, exact, allow_copy)
                        .await
                } else {
                    crate::links::import(&engine, req, exact, offer.total_bytes, None, allow_copy)
                        .await
                };
                match admission {
                    Ok(item) => {
                        acknowledge_transfer(&engine, &item.id, &offer).await;
                        Ok(offer.outcome())
                    }
                    Err(e) => {
                        inbox.restore(&offer);
                        Err(e)
                    }
                }
            }
        } else {
            Ok(None)
        };
        let _ = weak.upgrade_in_event_loop(move |card| {
            let Some(main) = owner.upgrade() else { return };
            let s = card.global::<Session>();
            s.set_busy(false);
            let app = main.global::<Session>();
            app.set_accepting(false);
            match result {
                Ok(outcome) => {
                    let taken = outcome == Some(Delivery::Accepted);
                    s.set_offer_id("".into());
                    if taken && !main.window().is_visible() {
                        let _ = crate::lifecycle::open(&main);
                        main.window().set_minimized(true);
                    }
                    app.invoke_act(crate::ActionId::Refresh, "".into());
                    // A job cancelled in the main window is cancelled in the browser too.
                    if !taken && outcome != Some(Delivery::Cancelled) {
                        app.invoke_act(
                            crate::ActionId::Notify,
                            "The browser will continue the download.".into(),
                        );
                    }
                    app.invoke_browser(crate::BrowserAction::Poll);
                }
                Err(e) => s.invoke_announce(e.to_string().into(), false),
            }
        });
    });
}

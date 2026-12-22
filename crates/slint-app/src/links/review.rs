use super::{enqueue, valid};
use crate::{App, Candidate, Session, Setting};
use bododownload_engine::{Download, DownloadState, Engine};
use slint::{ComponentHandle, Model, VecModel};
use std::{collections::HashSet, rc::Rc};
use url::Url;

pub(crate) fn parse(text: &str) -> Result<Vec<Url>, &'static str> {
    let mut seen = HashSet::new();
    let mut links = vec![];
    if text.len() > 256 * 1024 {
        return Err("Paste a smaller list of links.");
    }
    for token in text.split_whitespace() {
        if !valid(token) {
            return Err("Paste HTTP or HTTPS links, separated by spaces or lines.");
        }
        let mut url = Url::parse(token).map_err(|_| "Check this link and try again.")?;
        url.set_fragment(None);
        if seen.insert(url.clone()) {
            if links.len() >= 100 {
                return Err("Paste up to 100 different links at a time.");
            }
            links.push(url);
        }
    }
    if links.is_empty() {
        return Err("Paste an HTTP or HTTPS link.");
    }
    Ok(links)
}

/// Other apps can share a title or a message with the links. One bad link must not drop the rest.
#[cfg(any(target_os = "android", test))]
pub(crate) fn shared(text: &str) -> Result<Vec<Url>, &'static str> {
    let links: Vec<_> = text.split_whitespace().filter(|word| valid(word)).collect();
    parse(&links.join(" "))
}

fn candidate(url: &Url, existing: Option<&Download>, pending: bool) -> Candidate {
    let host = url.host_str().unwrap_or("Download");
    let name = url
        .path_segments()
        .and_then(|mut s| s.next_back())
        .filter(|n| !n.is_empty())
        .unwrap_or(host);
    let note = match existing.map(|d| d.state) {
        Some(DownloadState::Completed) => "Already downloaded",
        Some(DownloadState::Paused) => "Paused",
        Some(DownloadState::Failed) => "Previous download failed",
        Some(_) => "Already in queue",
        None if pending => "Already being added",
        _ => host,
    };
    Candidate {
        title: existing.map_or(name, |d| d.file_name.as_str()).into(),
        note: note.into(),
        checked: existing.is_none() && !pending,
    }
}

fn action(existing: Option<&Download>) -> (&'static str, crate::ActionId) {
    match existing.map(|d| d.state) {
        Some(DownloadState::Completed) => ("Open existing file", crate::ActionId::Open),
        Some(DownloadState::Paused) => ("Resume download", crate::ActionId::Resume),
        Some(_) => ("Show existing download", crate::ActionId::Details),
        None => ("Show downloads", crate::ActionId::Tab),
    }
}

/// A download that was just removed comes back first, or the action would skip it.
fn open_existing(s: &Session, cmd: crate::ActionId, id: &str) {
    s.invoke_act(crate::ActionId::Undo, id.into());
    s.invoke_act(cmd, id.into());
}

/// Return the single normalized URL only when it can be added immediately.
/// Otherwise the review sheet or a validation error owns the interaction.
pub(crate) fn prepare(app: &App, engine: &Engine, form: bool) -> Option<Url> {
    let s = app.global::<Session>();
    let urls = match parse(&s.get_link()) {
        Ok(urls) => urls,
        Err(e) => {
            s.invoke_act(crate::ActionId::Notify, e.into());
            return None;
        }
    };
    if form && urls.len() > 1 && !s.get_filename().trim().is_empty() {
        s.invoke_act(
            crate::ActionId::Notify,
            "Clear the custom file name to add several links.".into(),
        );
        return None;
    }
    let pending = s
        .get_pending()
        .iter()
        .filter(|p| p.error.is_empty())
        .map(|p| p.url.to_string())
        .collect::<HashSet<_>>();
    let mut previous = engine.existing_links(&urls);
    let rows = urls
        .iter()
        .map(|url| {
            candidate(
                url,
                previous.get(url.as_str()),
                pending.contains(url.as_str()),
            )
        })
        .collect::<Vec<_>>();
    let single = urls.len() == 1;
    if single && rows[0].checked {
        return urls.into_iter().next();
    }
    let existing = if single {
        previous.remove(urls[0].as_str())
    } else {
        None
    };
    let (label, cmd) = action(existing.as_ref());
    s.set_duplicate_action(label.into());
    s.set_chosen_links(rows.iter().filter(|r| r.checked).count() as i32);
    let duplicates = rows.iter().map(|r| !r.checked).collect::<Vec<_>>();
    let model = Rc::new(VecModel::from(rows));
    s.set_candidates(model.clone().into());
    let weak = app.as_weak();
    let worker = engine.clone();
    let original = s.get_link();
    let kind = if single {
        Setting::Duplicate
    } else {
        Setting::Review
    };
    s.on_review(move |event, i| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let s = app.global::<Session>();
        if s.get_setting() != kind || s.get_busy() {
            return;
        }
        if event == crate::ReviewAction::Toggle && !single {
            if let Some(mut row) = model.row_data(i as usize) {
                row.checked = !row.checked;
                s.set_chosen_links(s.get_chosen_links() + if row.checked { 1 } else { -1 });
                model.set_row_data(i as usize, row);
            }
            return;
        }
        if s.get_link() != original {
            s.invoke_cancel_setting();
            return;
        }
        if event == crate::ReviewAction::Existing && single {
            s.invoke_cancel_setting();
            if form {
                s.invoke_close_panel();
            }
            s.set_link("".into());
            s.invoke_tab(false);
            if let Some(d) = existing.as_ref() {
                open_existing(&s, cmd, &d.id);
            }
        } else if event == crate::ReviewAction::Again && single {
            s.invoke_cancel_setting();
            if form {
                super::submit::submit(&app, worker.clone(), Some(&urls[0]));
            } else {
                enqueue(
                    &app,
                    worker.clone(),
                    vec![(urls[0].to_string(), true)],
                    false,
                    None,
                );
            }
        } else if event == crate::ReviewAction::Download && !single {
            let selection = urls
                .iter()
                .zip(model.iter())
                .zip(&duplicates)
                .filter(|((_, row), _)| row.checked)
                .map(|((url, _), duplicate)| (url.to_string(), *duplicate))
                .collect::<Vec<_>>();
            if selection.is_empty() {
                return;
            }
            s.invoke_cancel_setting();
            enqueue(&app, worker.clone(), selection, form, None);
            if form {
                s.invoke_close_panel();
            }
            s.invoke_tab(false);
        }
    });
    s.set_setting(kind);
    None
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn browser(main: &App, card: &App, engine: &Engine) -> bool {
    let s = card.global::<Session>();
    let Some(d) = engine.existing(&s.get_offer_url()) else {
        return false;
    };
    let Ok(url) = Url::parse(&s.get_offer_url()) else {
        return false;
    };
    let id = s.get_offer_id();
    let (label, cmd) = action(Some(&d));
    s.set_candidates(Rc::new(VecModel::from(vec![candidate(&url, Some(&d), false)])).into());
    s.set_duplicate_action(label.into());
    let owner = main.as_weak();
    let weak = card.as_weak();
    s.on_review(move |event, _| {
        let (Some(app), Some(card)) = (owner.upgrade(), weak.upgrade()) else {
            return;
        };
        let s = card.global::<Session>();
        if s.get_setting() != Setting::Duplicate || s.get_offer_id() != id || s.get_busy() {
            return;
        }
        s.invoke_cancel_setting();
        if event == crate::ReviewAction::Again {
            s.invoke_browser(crate::BrowserAction::Copy);
        } else if event == crate::ReviewAction::Existing {
            // The last offer ends an app that has no visible window.
            crate::lifecycle::show(&app);
            s.invoke_browser(crate::BrowserAction::Cancel);
            open_existing(&app.global::<Session>(), cmd, &d.id);
        }
    });
    s.set_setting(Setting::Duplicate);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_text_keeps_every_link_that_works() {
        let text =
            "Show https://example.org/Show%20[1080p].mkv\nhttps://foo_bar.example.com/a.zip \
                    https://user@example.org/x";
        let links: Vec<_> = shared(text).unwrap().iter().map(Url::to_string).collect();
        assert_eq!(
            links,
            [
                "https://example.org/Show%20[1080p].mkv",
                "https://foo_bar.example.com/a.zip"
            ]
        );
        assert!(shared("Only a title").is_err());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn existing_browser_download_shows_the_app_before_the_offer_closes() {
        i_slint_backend_testing::init_no_event_loop();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let root = tempfile::tempdir().unwrap();
        let engine = Engine::open(root.path().join("state")).unwrap();
        engine.set_queue_held(true).unwrap();
        let url = "https://example.invalid/a.zip";
        let download = runtime
            .block_on(engine.add(bododownload_engine::AddRequest {
                url: url.into(),
                directory: root.path().to_string_lossy().into_owned(),
                file_name: None,
                connections: None,
            }))
            .unwrap();
        let (main, card) = (App::new().unwrap(), App::new().unwrap());
        let events = Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = events.clone();
        let weak = main.as_weak();
        let s = card.global::<Session>();
        s.on_browser(move |_| {
            let visible = weak.unwrap().window().is_visible();
            log.borrow_mut()
                .push(format!("closed, app shown: {visible}"));
        });
        let log = events.clone();
        main.global::<Session>()
            .on_act(move |cmd, id| log.borrow_mut().push(format!("{cmd:?} {id}")));
        s.set_offer_url(url.into());
        assert!(browser(&main, &card, &engine));
        s.invoke_review(crate::ReviewAction::Existing, 0);
        let id = download.id;
        assert_eq!(
            *events.borrow(),
            [
                "closed, app shown: true".to_string(),
                format!("Undo {id}"),
                format!("Details {id}")
            ]
        );
    }
    #[test]
    fn batch_normalizes_identity_keeps_signed_queries_and_masks_secrets() {
        let urls=parse("https://EXAMPLE.com:443/a.zip?token=key#one\nhttps://example.com/a.zip?token=key#two\r\n   https://example.com/a.zip?token=other").unwrap();
        assert_eq!(urls.len(), 2);
        let row = candidate(&urls[0], None, false);
        assert_eq!(row.title, "a.zip");
        assert_eq!(row.note, "example.com");
        assert!(row.checked);
        assert!(!candidate(&urls[1], None, true).checked);
    }
    #[test]
    fn invalid_or_excess_input_never_silently_partially_imports() {
        for bad in [
            "",
            "http://ok.test/ file:///x",
            "https://a:b@example.com/x",
            "http://a.test/ extra",
        ] {
            assert!(parse(bad).is_err());
        }
        let mut list = (0..100)
            .map(|i| format!("https://a.test/{i}\n"))
            .collect::<String>();
        assert_eq!(parse(&list).unwrap().len(), 100);
        list.push_str("https://a.test/100");
        assert!(parse(&list).is_err());
    }
}

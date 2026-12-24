use crate::App;
use bododownload_engine::{
    native::{Event, NativeWorker},
    Engine, Error, Result,
};
use slint::ComponentHandle;
use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::{c_char, CStr, CString},
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, LazyLock, Mutex,
    },
};

use tokio::sync::watch;

thread_local! {
    static WINDOW:RefCell<Option<slint::Weak<App>>>=const{RefCell::new(None)};
}
unsafe extern "C" {
    fn bodo_exclude_downloads(path: *const c_char) -> bool;
    fn bodo_scan();
    fn bodo_session_connect(inbox: *const c_char, records: *const u8, length: usize) -> bool;
    fn bodo_session_start(id: *const c_char, url: *const c_char, token: u64);
    fn bodo_session_finish(id: *const c_char);
}

fn exclude_from_backup(downloads: &Path) -> std::io::Result<()> {
    let path = CString::new(downloads.as_os_str().as_encoded_bytes())?;
    if !unsafe { bodo_exclude_downloads(path.as_ptr()) } {
        return Err(std::io::Error::other(
            "Could not exclude the downloads folder from backups",
        ));
    }
    Ok(())
}

pub fn connect(app: &App, downloads: &Path, state: &Path, engine: &Engine) -> Result<()> {
    exclude_from_backup(downloads)?;
    exclude_from_backup(&state.join("downloads"))?;
    engine.set_native_worker(Arc::new(Background))?;
    WINDOW.with(|slot| slot.replace(Some(app.as_weak())));
    deliver_link();
    Ok(())
}

pub fn scan() {
    unsafe { bodo_scan() }
}

#[no_mangle]
unsafe extern "C" fn bodo_scanned(value: *const c_char) {
    let code = unsafe { CStr::from_ptr(value) }
        .to_string_lossy()
        .into_owned();
    let _ = slint::invoke_from_event_loop(move || {
        WINDOW.with(|slot| {
            if let Some(app) = slot.borrow().as_ref().and_then(|w| w.upgrade()) {
                crate::network::scanned(&app, code);
            }
        })
    });
}

// A link that starts the app arrives before its window.
static OPENED: Mutex<Option<String>> = Mutex::new(None);

#[no_mangle]
unsafe extern "C" fn bodo_opened(value: *const c_char) {
    let link = unsafe { CStr::from_ptr(value) }
        .to_string_lossy()
        .into_owned();
    if let Ok(mut opened) = OPENED.lock() {
        opened.replace(link);
    }
    let _ = slint::invoke_from_event_loop(deliver_link);
}

fn deliver_link() {
    WINDOW.with(|slot| {
        let Some(app) = slot.borrow().as_ref().and_then(|w| w.upgrade()) else {
            return;
        };
        let link = OPENED.lock().ok().and_then(|mut opened| opened.take());
        if let Some(link) = link {
            crate::network::opened(&app, &link);
        }
    });
}

struct Background;

// UIKit may suspend the whole process between two URLSession callbacks.
// Preserve the latest scene state even when there is no active download.
static ACTIVE: LazyLock<watch::Sender<bool>> = LazyLock::new(Default::default);

#[no_mangle]
extern "C" fn bodo_session_active(active: bool) {
    ACTIVE.send_replace(active);
}

type Subscriber = (String, watch::Sender<Option<Event>>);
// A per-attempt token keeps late callbacks from overwriting a newer attempt.
static SUBSCRIBERS: LazyLock<Mutex<HashMap<u64, Subscriber>>> = LazyLock::new(Default::default);

impl NativeWorker for Background {
    fn foreground(&self) -> watch::Receiver<bool> {
        ACTIVE.subscribe()
    }

    fn connect(&self, inbox: &Path, candidates: &HashMap<String, String>) -> Result<()> {
        let directory = CString::new(inbox.as_os_str().as_encoded_bytes())
            .map_err(|_| Error::InvalidDirectory)?;
        let records = serde_json::to_vec(candidates)?;
        // Foundation copies both buffers before returning.
        if !unsafe { bodo_session_connect(directory.as_ptr(), records.as_ptr(), records.len()) } {
            return Err(Error::HttpInitialization);
        }
        Ok(())
    }

    fn start(&self, id: &str, url: &str, events: watch::Sender<Option<Event>>) -> Result<()> {
        static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);
        let key = CString::new(id).map_err(|_| Error::InvalidStage)?;
        let url = CString::new(url).map_err(|_| Error::InvalidUrl)?;
        let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
        SUBSCRIBERS
            .lock()
            .map_err(|_| Error::Worker)?
            .insert(token, (id.to_owned(), events));
        unsafe { bodo_session_start(key.as_ptr(), url.as_ptr(), token) };
        Ok(())
    }

    fn finish(&self, id: &str) {
        if let Ok(mut subscribers) = SUBSCRIBERS.lock() {
            subscribers.retain(|_, (key, _)| key != id);
        }
        if let Ok(key) = CString::new(id) {
            unsafe { bodo_session_finish(key.as_ptr()) };
        }
    }
}

#[no_mangle]
unsafe extern "C" fn bodo_session_event(
    token: u64,
    received: i64,
    total: i64,
    response: *const u8,
    length: usize,
) {
    let event = if !response.is_null() {
        // The NSData lives for the duration of this callback.
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(response, length) })
            .map(Event::Complete)
            .unwrap_or(Event::Failed)
    } else {
        Event::Progress {
            received: received.max(0) as u64,
            total: total.try_into().ok(),
        }
    };
    notify(token, event);
}

#[no_mangle]
extern "C" fn bodo_session_failed(token: u64, interrupted: bool, storage: bool) {
    notify(
        token,
        if interrupted {
            Event::Interrupted
        } else if storage {
            Event::StorageFailure
        } else {
            Event::Failed
        },
    );
}

fn notify(token: u64, event: Event) {
    if let Ok(mut subscribers) = SUBSCRIBERS.lock() {
        if let Some((_, sender)) = subscribers.get(&token) {
            let terminal = !matches!(event, Event::Progress { .. });
            let _ = sender.send(Some(event));
            if terminal {
                subscribers.remove(&token);
            }
        }
    }
}

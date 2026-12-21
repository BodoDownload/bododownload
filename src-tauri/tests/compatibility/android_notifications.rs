use crate::notification_batch::TransferBatch;
use std::collections::{hash_map::DefaultHasher, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use bododownload_engine::{DownloadErrorCode, DownloadState, Engine, TransferEnded};
use tauri::{plugin::PermissionState, webview::PageLoadEvent, AppHandle, Builder, Manager, Wry};
use tauri_plugin_notification::{Action, ActionType, Channel, NotificationExt, Visibility};
use tokio::sync::{broadcast::error::RecvError, Notify};

const CHANNEL_ID: &str = "download-results";
const VIEW_RESULT: &str = "download-view";
const RETRY_RESULT: &str = "download-retry";
const DOWNLOAD_ID: &str = "downloadId";
const RETRY: &str = "retry";
const MAX_RECENT_RETRIES: usize = 64;

#[derive(Default)]
struct NotificationReady(Arc<Notify>);

pub(crate) fn install(builder: Builder<Wry>) -> Builder<Wry> {
    builder
        .plugin(tauri_plugin_notification::init())
        .manage(NotificationReady::default())
        .on_page_load(|webview, payload| {
            if webview.label() == "main" && payload.event() == PageLoadEvent::Finished {
                webview.state::<NotificationReady>().0.notify_one();
            }
        })
}

#[tauri::command]
pub(crate) async fn get_notification_permission(app: AppHandle) -> Result<&'static str, String> {
    notification_permission(app, false).await
}

#[tauri::command]
pub(crate) async fn request_notification_permission(
    app: AppHandle,
) -> Result<&'static str, String> {
    notification_permission(app, true).await
}

async fn notification_permission(app: AppHandle, request: bool) -> Result<&'static str, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let notification = app.notification();
        let permission = if request {
            notification.request_permission()
        } else {
            notification.permission_state()
        };
        permission
            .map(permission_label)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

fn permission_label(state: PermissionState) -> &'static str {
    match state {
        PermissionState::Granted => "granted",
        PermissionState::Denied => "denied",
        PermissionState::Prompt | PermissionState::PromptWithRationale => "prompt",
    }
}

pub(crate) fn setup(app: &AppHandle) {
    let app = app.clone();
    let mut events = app.state::<Engine>().transfer_events();
    let ready = app.state::<NotificationReady>().0.clone();
    tauri::async_runtime::spawn(async move {
        // The Android plugin initializes its native notification manager when its WebView loads.
        // Subscribe before restored downloads start so their live results can be delivered afterward.
        ready.notified().await;
        let retries = Arc::new(Mutex::new(RecentRetries::default()));
        let setup = tauri::async_runtime::spawn_blocking({
            let app = app.clone();
            let retries = Arc::clone(&retries);
            move || configure(&app, retries)
        });
        match setup.await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                eprintln!("Could not configure Android download notifications: {error}");
                return;
            }
            Err(error) => {
                eprintln!("Android notification setup stopped: {error}");
                return;
            }
        }

        let mut batch = TransferBatch::default();
        loop {
            let event = match events.recv().await {
                Ok(event) => event,
                Err(RecvError::Lagged(_)) => {
                    batch.interrupt();
                    continue;
                }
                Err(RecvError::Closed) => break,
            };
            let all_done = batch.finished(&event);
            if !matches!(
                event.state,
                DownloadState::Completed | DownloadState::Failed
            ) {
                continue;
            }
            let app = app.clone();
            let retries = Arc::clone(&retries);
            let posted = tauri::async_runtime::spawn_blocking(move || {
                show_result(&app, &event, &retries)?;
                if all_done {
                    show_all_done(&app)?;
                }
                Ok::<(), tauri_plugin_notification::Error>(())
            });
            match posted.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => eprintln!("Could not post Android download result: {error}"),
                Err(error) => eprintln!("Android result notification stopped: {error}"),
            }
        }
    });
}

fn configure(
    app: &AppHandle,
    retries: Arc<Mutex<RecentRetries>>,
) -> tauri_plugin_notification::Result<()> {
    let notification = app.notification();
    notification.create_channel(
        Channel::builder(CHANNEL_ID, "Download results")
            .description("Finished and failed BodoDownload transfers")
            .visibility(Visibility::Private)
            .build(),
    )?;
    notification.register_action_types(vec![
        ActionType::builder(VIEW_RESULT)
            .actions(vec![Action::builder("view", "View in BodoDownload").build()])
            .build(),
        ActionType::builder(RETRY_RESULT)
            .actions(vec![Action::builder(RETRY, "Retry").build()])
            .build(),
    ])?;
    let app = app.clone();
    notification.on_action(move |event| {
        if event.action_id() != RETRY {
            // Both the notification tap and the View action already open the Android activity.
            return;
        }
        let Some(notification) = event.notification() else {
            return;
        };
        let Some(id) = notification
            .extra()
            .get(DOWNLOAD_ID)
            .and_then(serde_json::Value::as_str)
        else {
            return;
        };
        if !retries
            .lock()
            .expect("notification retries poisoned")
            .take(notification.id(), id)
        {
            return;
        }
        let id = id.to_owned();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let engine = app.state::<Engine>();
            if engine.download(&id).is_ok_and(|download| {
                download.state == DownloadState::Failed && download.error_code.is_none()
            }) && engine.resume(&id).is_ok()
            {
                crate::android::keep_transfers_active(&app);
            }
        });
    })
}

fn show_result(
    app: &AppHandle,
    event: &TransferEnded,
    retries: &Mutex<RecentRetries>,
) -> tauri_plugin_notification::Result<()> {
    let notification = app.notification();
    if notification.permission_state()? != PermissionState::Granted {
        return Ok(());
    }
    let Ok(download) = app.state::<Engine>().download(&event.id) else {
        return Ok(());
    };
    if download.state != event.state {
        return Ok(());
    }
    let (title, action) = match (event.state, download.error_code) {
        (DownloadState::Completed, _) => ("Download finished", VIEW_RESULT),
        (DownloadState::Failed, Some(DownloadErrorCode::LinkRefreshRequired)) => {
            ("Download needs a fresh link", VIEW_RESULT)
        }
        (DownloadState::Failed, None) => ("Download failed", RETRY_RESULT),
        _ => return Ok(()),
    };

    let notification_id = result_id(&event.id);
    {
        let mut retries = retries.lock().expect("notification retries poisoned");
        retries.forget(notification_id);
        if action == RETRY_RESULT {
            retries.remember(notification_id, event.id.clone());
        }
    }
    let result = notification
        .builder()
        .id(notification_id)
        .title(title)
        .body(&event.file_name)
        .channel_id(CHANNEL_ID)
        .action_type_id(action)
        .extra(DOWNLOAD_ID, &event.id)
        .show();
    if result.is_err() {
        retries
            .lock()
            .expect("notification retries poisoned")
            .forget(notification_id);
    }
    result
}

fn show_all_done(app: &AppHandle) -> tauri_plugin_notification::Result<()> {
    let notification = app.notification();
    if notification.permission_state()? != PermissionState::Granted {
        return Ok(());
    }
    notification
        .builder()
        .id(999)
        .title("All downloads finished")
        .channel_id(CHANNEL_ID)
        .show()
}

fn result_id(id: &str) -> i32 {
    let mut hash = DefaultHasher::new();
    id.hash(&mut hash);
    // Keep away from the fixed foreground transfer notification and Android's sentinel value.
    const FIRST_RESULT_ID: i32 = 1_000;
    FIRST_RESULT_ID + (hash.finish() % (i32::MAX - FIRST_RESULT_ID) as u64) as i32
}

#[derive(Default)]
struct RecentRetries(VecDeque<(i32, String)>);

impl RecentRetries {
    fn remember(&mut self, notification: i32, id: String) {
        if self.0.len() == MAX_RECENT_RETRIES {
            self.0.pop_front();
        }
        self.0.push_back((notification, id));
    }

    fn forget(&mut self, notification: i32) {
        self.0.retain(|(candidate, _)| *candidate != notification);
    }

    fn take(&mut self, notification: i32, id: &str) -> bool {
        let position = self
            .0
            .iter()
            .position(|(candidate, download)| *candidate == notification && download == id);
        position
            .and_then(|position| self.0.remove(position))
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_response_matches_the_android_ipc_contract() {
        assert_eq!(permission_label(PermissionState::Granted), "granted");
        assert_eq!(permission_label(PermissionState::Denied), "denied");
        assert_eq!(permission_label(PermissionState::Prompt), "prompt");
        assert_eq!(
            permission_label(PermissionState::PromptWithRationale),
            "prompt"
        );
    }

    #[test]
    fn only_consumes_a_retry_that_this_process_issued_for_the_download() {
        let mut retries = RecentRetries::default();
        retries.remember(1_000, "download-a".into());
        assert!(!retries.take(1_001, "download-a"));
        assert!(!retries.take(1_000, "download-b"));
        assert!(retries.take(1_000, "download-a"));
        assert!(!retries.take(1_000, "download-a"));
    }
}

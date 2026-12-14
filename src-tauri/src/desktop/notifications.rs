use crate::notification_batch::TransferBatch;
use bododownload_engine::{DownloadErrorCode, DownloadState, Engine, TransferEnded};
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::{Action, ActionType, NotificationExt};
use tokio::sync::broadcast::error::RecvError;

const COMPLETED: &str = "download-completed";
const FAILED: &str = "download-failed";
const REFRESH_LINK: &str = "download-needs-link";
const DOWNLOAD_ID: &str = "downloadId";
const OPEN: &str = "open";
const REVEAL: &str = "reveal";
const RETRY: &str = "retry";
const VIEW: &str = "view";

pub(super) fn setup(app: &AppHandle) -> tauri_plugin_notification::Result<()> {
    let notification = app.notification();
    notification.register_action_types(vec![
        ActionType::builder(COMPLETED)
            .actions(vec![
                Action::builder(OPEN, "Open").build(),
                Action::builder(REVEAL, "Show in folder").build(),
            ])
            .build(),
        ActionType::builder(FAILED)
            .actions(vec![Action::builder(RETRY, "Retry").build()])
            .build(),
        ActionType::builder(REFRESH_LINK)
            .actions(vec![Action::builder(VIEW, "Open BodoDownload").build()])
            .build(),
    ])?;
    notification.on_action({
        let app = app.clone();
        move |event| {
            let app = app.clone();
            let action = event.action_id().to_owned();
            let id = event
                .notification()
                .and_then(|data| data.extra().get(DOWNLOAD_ID))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            tauri::async_runtime::spawn(async move {
                perform_action(&app, &action, id.as_deref()).await;
            });
        }
    })?;

    let app = app.clone();
    let mut events = app.state::<Engine>().transfer_events();
    tauri::async_runtime::spawn(async move {
        let mut batch = TransferBatch::default();
        loop {
            match events.recv().await {
                Ok(event) => {
                    let all_done = batch.finished(&event);
                    if event.state == DownloadState::Failed {
                        let app = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let inbox = app.state::<crate::incoming::desktop::Inbox>();
                            if inbox
                                .reportable_failure(&app.state::<Engine>(), &event.id)
                                .await
                                .is_some()
                            {
                                show_transfer_notification(&app, &event);
                            }
                        });
                    } else {
                        show_transfer_notification(&app, &event);
                    }
                    if all_done {
                        let _ = app
                            .notification()
                            .builder()
                            .title("All downloads finished")
                            .show();
                    }
                }
                Err(RecvError::Lagged(_)) => batch.interrupt(),
                Err(RecvError::Closed) => break,
            }
        }
    });
    Ok(())
}

fn show_transfer_notification(app: &AppHandle, event: &TransferEnded) {
    let (title, action_type) = match event.state {
        DownloadState::Completed => ("Download finished", COMPLETED),
        DownloadState::Failed => {
            let Ok(download) = app.state::<Engine>().download(&event.id) else {
                return;
            };
            if download.state != DownloadState::Failed {
                return;
            }
            if download.error_code == Some(DownloadErrorCode::LinkRefreshRequired) {
                ("Download needs a fresh link", REFRESH_LINK)
            } else {
                ("Download failed", FAILED)
            }
        }
        _ => return,
    };
    let _ = app
        .notification()
        .builder()
        .title(title)
        .body(&event.file_name)
        .extra(DOWNLOAD_ID, &event.id)
        .action_type_id(action_type)
        .show();
}

async fn perform_action(app: &AppHandle, action: &str, id: Option<&str>) {
    let engine = app.state::<Engine>();
    if let Some(id) = id {
        match action {
            OPEN | REVEAL => {
                if let Ok(path) = crate::completed_file(&engine, id) {
                    let open = action == OPEN;
                    let opened = tauri::async_runtime::spawn_blocking(move || {
                        if open {
                            tauri_plugin_opener::open_path(path, None::<&str>)
                        } else {
                            tauri_plugin_opener::reveal_item_in_dir(path)
                        }
                    });
                    if opened.await.is_ok_and(|result| result.is_ok()) {
                        return;
                    }
                }
            }
            RETRY => {
                if engine.download(id).is_ok_and(|download| {
                    download.state == DownloadState::Failed && download.error_code.is_none()
                }) && engine.resume(id).is_ok()
                {
                    #[cfg(windows)]
                    super::native_queue::refresh(app);
                    return;
                }
            }
            _ => {}
        }
    }
    super::open_main_window(app);
}

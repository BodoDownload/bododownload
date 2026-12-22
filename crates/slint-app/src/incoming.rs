use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IncomingDownload {
    pub(crate) url: String,
    pub(crate) file_name: Option<String>,
    pub(crate) total_bytes: Option<u64>,
    pub(crate) offer_id: Option<String>,
    pub(crate) expires_at_ms: Option<u64>,
    pub(crate) captured: bool,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) mod desktop {
    use super::IncomingDownload;
    use crate::browser_host::{offer_from_args, Delivery, Offer};
    use bododownload_engine::{Download, DownloadErrorCode, DownloadState, Engine};
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::time::Duration;
    use tokio::time::Instant;

    #[derive(Default)]
    pub(crate) struct Inbox {
        offers: Mutex<Offers>,
        // A server can refuse a request before add_with_expected_length returns.
        // Serialize failure reporting with the decision to return it to Chrome.
        pub(crate) admission: tokio::sync::Mutex<()>,
    }

    #[derive(Default)]
    struct Offers {
        pending: VecDeque<Offer>,
        active: Option<Offer>,
        claiming: bool,
        exiting: bool,
    }

    impl Inbox {
        pub(crate) fn receive(&self, args: &[String]) {
            let Some(offer) = offer_from_args(args) else {
                return;
            };
            self.enqueue(offer);
        }

        fn enqueue(&self, offer: Offer) {
            let mut offers = self.offers.lock().expect("browser inbox poisoned");
            offers.pending.retain(Offer::is_live);
            if offers
                .pending
                .iter()
                .chain(&offers.active)
                .any(|entry| entry.id == offer.id)
            {
                return;
            }
            if offers.exiting || offers.pending.len() == 8 {
                let _ = offer.finish(Delivery::Declined);
                return;
            }
            offers.pending.push_back(offer);
        }

        pub(crate) fn next(&self) -> Option<IncomingDownload> {
            let mut offers = self.offers.lock().expect("browser inbox poisoned");
            if offers.active.as_ref().is_some_and(Offer::is_live) {
                return None;
            }
            offers.pending.retain(Offer::is_live);
            offers.active = offers.pending.pop_front();
            offers.claiming = false;
            offers.active.as_ref().map(|offer| IncomingDownload {
                url: offer.url.clone(),
                file_name: offer.file_name.clone(),
                total_bytes: offer.total_bytes,
                offer_id: Some(offer.id.clone()),
                expires_at_ms: offer.expires_at_ms,
                captured: offer.captured,
            })
        }

        pub(crate) async fn reportable_failure(
            &self,
            engine: &Engine,
            id: &str,
        ) -> Option<Download> {
            let failed = engine.download(id).ok()?;
            let pending = {
                let offers = self.offers.lock().expect("browser inbox poisoned");
                offers.claiming
                    && offers
                        .active
                        .as_ref()
                        .is_some_and(|offer| offer.captured && offer.url == failed.url)
            };
            if pending {
                drop(self.admission.lock().await);
            }
            engine
                .download(id)
                .ok()
                .filter(|job| job.state == DownloadState::Failed)
        }

        pub(crate) fn is_active(&self, id: &str) -> bool {
            let offers = self.offers.lock().expect("browser inbox poisoned");
            offers
                .active
                .as_ref()
                .is_some_and(|offer| offer.id == id && offer.is_live())
        }

        pub(crate) fn claim(&self, id: &str) -> Option<Offer> {
            let mut offers = self.offers.lock().expect("browser inbox poisoned");
            if offers.claiming {
                return None;
            }
            let offer = offers
                .active
                .as_ref()
                .filter(|offer| offer.id == id && offer.is_live())?
                .clone();
            // Keep the active offer visible to the native close handler while adding.
            offers.claiming = true;
            Some(offer)
        }

        pub(crate) fn restore(&self, offer: &Offer) {
            let mut offers = self.offers.lock().expect("browser inbox poisoned");
            if offers
                .active
                .as_ref()
                .is_some_and(|active| active.id == offer.id)
            {
                offers.claiming = false;
            }
        }

        /// The native close button cancels only the visible offer. The person never
        /// saw any of the pending offers, so return those to the browser.
        pub(crate) fn close_window(&self) -> bool {
            let mut offers = self.offers.lock().expect("browser inbox poisoned");
            if let Some(offer) = offers.active.take() {
                let _ = offer.finish(Delivery::Cancelled);
            }
            for offer in offers.pending.drain(..) {
                let _ = offer.finish(Delivery::Declined);
            }
            std::mem::take(&mut offers.claiming)
        }

        /// A second launch can deliver another offer between the last frontend
        /// check and window teardown. Once committed to exit, decline later arrivals.
        pub(crate) fn idle(&self, exiting: bool) -> bool {
            let mut offers = self.offers.lock().expect("browser inbox poisoned");
            if offers
                .active
                .iter()
                .chain(&offers.pending)
                .any(Offer::is_live)
            {
                return false;
            }
            offers.exiting |= exiting;
            true
        }
    }

    /// add_with_expected_length has already persisted this job. A fresh snapshot
    /// distinguishes a job waiting for a slot (Queued) from a worker starting it
    /// (Preparing). Allow early server refusals to fall back to the browser, but a
    /// slow connection is still a valid admission to the queue.
    pub(crate) async fn acknowledge_transfer(
        engine: &Engine,
        id: &str,
        offer: &Offer,
    ) -> Option<Download> {
        // Leave time to relay an acknowledgement even for a late Start click.
        let budget = offer.remaining().saturating_sub(Duration::from_millis(500));
        let deadline = Instant::now() + budget.min(Duration::from_secs(8));
        while offer.is_live() {
            let Ok(download) = engine.download(id) else {
                break;
            };
            if download.state == DownloadState::Canceled {
                let _ = offer.finish(Delivery::Cancelled);
                return None;
            }
            // A browser fallback cannot enforce an expected digest, even if
            // the server refused the request before sending any bytes.
            if offer.captured
                && download.error_code != Some(DownloadErrorCode::IntegrityFailure)
                && (download.state == DownloadState::Failed
                    || matches!((offer.total_bytes, download.total_bytes), (Some(a), Some(b)) if a != b))
                && !engine
                    .transfer_activity(id)
                    .is_ok_and(|activity| activity.has_checksum)
            {
                break;
            }
            if offer.captured
                && matches!(
                    download.state,
                    DownloadState::Preparing | DownloadState::Downloading
                )
                && download.bytes_written == 0
                && Instant::now() < deadline
            {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
            if offer.finish(Delivery::Accepted).is_ok() {
                return Some(download);
            }
            break;
        }
        // The host may have disconnected, or the window may have closed while
        // the queue was being saved. Never keep an unacknowledged job running.
        if engine.cancel(id).is_ok() {
            // This attempt never became an app download. Discard its canceled
            // entry without touching a completed file or user-owned history.
            let _ = engine.remove(id);
        }
        let _ = offer.finish(Delivery::Declined);
        None
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use bododownload_engine::AddRequest;
        use std::fs;
        use tempfile::TempDir;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        async fn add(engine: &Engine, dir: &TempDir, offer: &Offer) -> Download {
            engine
                .add_with_expected_length(
                    AddRequest {
                        url: offer.url.clone(),
                        directory: dir.path().display().to_string(),
                        file_name: offer.file_name.clone(),
                        connections: Some(1),
                    },
                    offer.total_bytes,
                )
                .await
                .unwrap()
        }

        #[tokio::test]
        async fn held_offer_is_accepted_and_persisted_without_opening_a_connection() {
            let dir = tempfile::tempdir().unwrap();
            let state = dir.path().join("state");
            let engine = Engine::open(state.clone()).unwrap();
            engine.set_queue_held(true).unwrap();
            let offer = Offer::fixture(dir.path());
            let job = add(&engine, &dir, &offer).await;
            let receipt = tokio::time::timeout(
                Duration::from_secs(1),
                acknowledge_transfer(&engine, &job.id, &offer),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(receipt.state, DownloadState::Queued);
            assert_eq!(
                fs::read_to_string(dir.path().join("result")).unwrap(),
                "accepted"
            );
            drop(engine);
            let reopened = Engine::open(state).unwrap();
            assert!(reopened.settings().queue_held);
            assert_eq!(
                reopened.download(&job.id).unwrap().state,
                DownloadState::Queued
            );
        }

        #[tokio::test]
        async fn policy_blocked_offer_is_accepted_as_queued() {
            let dir = tempfile::tempdir().unwrap();
            let engine = Engine::open(dir.path().join("state")).unwrap();
            engine
                .set_transfer_policy(bododownload_engine::TransferPolicy {
                    wifi_only: true,
                    ..Default::default()
                })
                .unwrap();
            let offer = Offer::fixture(dir.path());
            let job = add(&engine, &dir, &offer).await;
            let receipt = acknowledge_transfer(&engine, &job.id, &offer)
                .await
                .unwrap();
            assert_eq!(receipt.state, DownloadState::Queued);
            assert_eq!(
                fs::read_to_string(dir.path().join("result")).unwrap(),
                "accepted"
            );
            assert!(!engine.has_transfer_work());
        }

        #[tokio::test]
        async fn checksum_failure_stays_in_app_instead_of_resuming_in_chrome() {
            let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let dir = tempfile::tempdir().unwrap();
            let engine = Engine::open(dir.path().join("state")).unwrap();
            let mut offer = Offer::fixture(dir.path());
            offer.url = format!("http://{}/file", server.local_addr().unwrap());
            offer.total_bytes = Some(3);
            let mut events = engine.transfer_events();
            let job = add(&engine, &dir, &offer).await;
            let (mut client, _) = server.accept().await.unwrap();
            let mut buf = [0; 4096];
            assert!(client.read(&mut buf).await.unwrap() > 0);
            client.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nRepr-Digest: sha-256=:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=:\r\n\r\naxc").await.unwrap();
            let failure = tokio::time::timeout(Duration::from_secs(3), events.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(failure.state, DownloadState::Failed);
            let receipt = acknowledge_transfer(&engine, &job.id, &offer)
                .await
                .unwrap();
            assert_eq!(
                receipt.error_code,
                Some(DownloadErrorCode::IntegrityFailure)
            );
            assert_eq!(
                engine.download(&job.id).unwrap().state,
                DownloadState::Failed
            );
            assert_eq!(
                fs::read_to_string(dir.path().join("result")).unwrap(),
                "accepted"
            );
            assert!(!dir.path().join("file.bin").exists());
        }

        #[tokio::test]
        async fn manual_checksum_keeps_an_early_refusal_in_the_app() {
            let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let dir = tempfile::tempdir().unwrap();
            let engine = Engine::open(dir.path().join("state")).unwrap();
            let mut offer = Offer::fixture(dir.path());
            offer.url = format!("http://{}/file", server.local_addr().unwrap());
            let mut events = engine.transfer_events();
            let job = engine
                .import_verified(
                    AddRequest {
                        url: offer.url.clone(),
                        directory: dir.path().display().to_string(),
                        file_name: offer.file_name.clone(),
                        connections: Some(1),
                    },
                    offer.total_bytes,
                    true,
                    false,
                    [1; 32],
                )
                .await
                .unwrap();
            let (mut client, _) = server.accept().await.unwrap();
            assert!(client.read(&mut [0; 4096]).await.unwrap() > 0);
            client
                .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
            let failure = tokio::time::timeout(Duration::from_secs(3), events.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(failure.state, DownloadState::Failed);
            let receipt = acknowledge_transfer(&engine, &job.id, &offer)
                .await
                .unwrap();
            assert_eq!(receipt.state, DownloadState::Failed);
            assert_eq!(
                fs::read_to_string(dir.path().join("result")).unwrap(),
                "accepted"
            );
        }

        #[tokio::test]
        async fn full_queue_and_slow_first_byte_keep_both_downloads() {
            let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let slow = tempfile::tempdir().unwrap();
            let waiting = tempfile::tempdir().unwrap();
            let engine = Engine::open(slow.path().join("state")).unwrap();
            engine.set_max_active(1).unwrap();
            let mut first = Offer::fixture(slow.path());
            first.url = format!("http://{}/slow", server.local_addr().unwrap());
            let active = add(&engine, &slow, &first).await;
            // Keep the origin connected, but withhold every byte until acknowledged.
            let (_connection, _) = tokio::time::timeout(Duration::from_secs(3), server.accept())
                .await
                .unwrap()
                .unwrap();
            let second = Offer::fixture(waiting.path());
            let queued = add(&engine, &waiting, &second).await;
            let receipt = acknowledge_transfer(&engine, &queued.id, &second)
                .await
                .unwrap();
            assert_eq!(receipt.state, DownloadState::Queued);
            let receipt = acknowledge_transfer(&engine, &active.id, &first)
                .await
                .unwrap();
            assert_eq!(receipt.state, DownloadState::Preparing);
            assert_eq!(receipt.bytes_written, 0);
            for dir in [&slow, &waiting] {
                assert_eq!(
                    fs::read_to_string(dir.path().join("result")).unwrap(),
                    "accepted"
                );
            }
            engine.cancel(&queued.id).unwrap();
            engine.cancel(&active.id).unwrap();
        }

        #[tokio::test]
        async fn refusal_or_wrong_length_returns_the_offer_to_the_browser() {
            for response in [
                "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n",
                "HTTP/1.1 410 Gone\r\nContent-Length: 0\r\n\r\n",
                "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nlogin",
            ] {
                let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let dir = tempfile::tempdir().unwrap();
                let mut offer = Offer::fixture(dir.path());
                offer.url = format!("http://{}/file", server.local_addr().unwrap());
                let engine = Engine::open(dir.path().join("state")).unwrap();
                let inbox = Inbox::default();
                inbox.enqueue(offer.clone());
                assert!(inbox.next().is_some());
                let guard = inbox.admission.lock().await;
                assert!(inbox.claim(&offer.id).is_some());
                let mut events = engine.transfer_events();
                let job = add(&engine, &dir, &offer).await;
                let origin = tokio::spawn(async move {
                    let (mut client, _) = server.accept().await.unwrap();
                    let mut buf = [0; 4096];
                    assert!(client.read(&mut buf).await.unwrap() > 0);
                    client.write_all(response.as_bytes()).await.unwrap();
                });
                let event = tokio::time::timeout(Duration::from_secs(3), events.recv())
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(event.state, DownloadState::Failed);
                let notification = inbox.reportable_failure(&engine, &event.id);
                tokio::pin!(notification);
                assert!(
                    tokio::time::timeout(Duration::from_millis(10), &mut notification)
                        .await
                        .is_err()
                );
                let receipt = acknowledge_transfer(&engine, &job.id, &offer).await;
                drop(guard);
                assert!(notification.await.is_none());
                origin.await.unwrap();
                assert!(receipt.is_none());
                assert!(engine.list().is_empty());
                assert_eq!(
                    fs::read_to_string(dir.path().join("result")).unwrap(),
                    "declined"
                );
                assert!(!dir.path().join("file.bin").exists());
            }
        }

        #[tokio::test]
        async fn disconnected_offer_cannot_leave_a_queued_transfer() {
            let dir = tempfile::tempdir().unwrap();
            let engine = Engine::open(dir.path().join("state")).unwrap();
            engine.set_queue_held(true).unwrap();
            let offer = Offer::fixture(dir.path());
            let job = add(&engine, &dir, &offer).await;
            fs::remove_file(dir.path().join("offer.json")).unwrap();
            assert!(acknowledge_transfer(&engine, &job.id, &offer)
                .await
                .is_none());
            assert!(engine.list().is_empty());
            assert!(!dir.path().join("result").exists());
        }

        #[test]
        fn an_offer_arriving_before_teardown_survives_and_one_after_exit_goes_back() {
            let first = tempfile::tempdir().unwrap();
            let later = tempfile::tempdir().unwrap();
            let inbox = Inbox::default();
            assert!(inbox.next().is_none());
            inbox.enqueue(Offer::fixture(first.path()));
            assert!(!inbox.idle(false));
            let id = inbox.next().unwrap().offer_id.unwrap();
            let claim = inbox.claim(&id).unwrap();
            inbox.restore(&claim);
            inbox
                .claim(&id)
                .unwrap()
                .finish(Delivery::Declined)
                .unwrap();
            assert!(inbox.idle(true));
            inbox.enqueue(Offer::fixture(later.path()));
            assert_eq!(
                fs::read_to_string(later.path().join("result")).unwrap(),
                "declined"
            );
        }

        #[tokio::test]
        async fn a_user_cancellation_does_not_restart_the_browser_download() {
            let dir = tempfile::tempdir().unwrap();
            let engine = Engine::open(dir.path().join("state")).unwrap();
            engine.set_queue_held(true).unwrap();
            let offer = Offer::fixture(dir.path());
            let job = add(&engine, &dir, &offer).await;
            engine.cancel(&job.id).unwrap();
            assert!(acknowledge_transfer(&engine, &job.id, &offer)
                .await
                .is_none());
            assert_eq!(
                fs::read_to_string(dir.path().join("result")).unwrap(),
                "cancelled"
            );
        }

        #[test]
        fn a_withdrawn_offer_releases_the_window_for_the_next_download() {
            let first = tempfile::tempdir().unwrap();
            let second = tempfile::tempdir().unwrap();
            let inbox = Inbox::default();
            let offer = Offer::fixture(first.path());
            let next = Offer::fixture(second.path());
            inbox.enqueue(offer.clone());
            inbox.enqueue(next.clone());
            assert!(inbox.next().is_some());
            assert!(inbox.is_active(&offer.id));
            assert!(!inbox.is_active(&next.id));
            fs::remove_file(first.path().join("offer.json")).unwrap();
            assert!(!inbox.is_active(&offer.id));
            assert!(inbox.claim(&offer.id).is_none());
            assert_eq!(inbox.next().unwrap().offer_id, Some(next.id));
        }

        #[test]
        fn native_close_cancels_current_and_returns_unseen_offers() {
            let current = tempfile::tempdir().unwrap();
            let unseen = tempfile::tempdir().unwrap();
            let inbox = Inbox::default();
            inbox.enqueue(Offer::fixture(current.path()));
            let draft = inbox.next().unwrap();
            assert!(draft.captured);
            let id = draft.offer_id.unwrap();
            let claimed = inbox.claim(&id).unwrap();
            assert!(inbox.claim(&id).is_none());
            inbox.enqueue(Offer::fixture(unseen.path()));
            assert!(!inbox.idle(true));
            inbox.close_window();
            assert!(!claimed.is_live());
            assert_eq!(
                fs::read_to_string(current.path().join("result")).unwrap(),
                "cancelled"
            );
            assert_eq!(
                fs::read_to_string(unseen.path().join("result")).unwrap(),
                "declined"
            );
            assert!(inbox.idle(false));
        }
    }
}

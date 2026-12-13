use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IncomingDownload {
    pub(crate) url: String,
    pub(crate) file_name: Option<String>,
    pub(crate) total_bytes: Option<u64>,
    pub(crate) offer_id: Option<String>,
    pub(crate) expires_at_ms: Option<u64>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) mod desktop {
    use super::IncomingDownload;
    use crate::browser_host::{offer_from_args, Offer};
    use bododownload_engine::{Download, DownloadState, Engine};
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::time::Duration;

    #[derive(Default)]
    pub(crate) struct Inbox(Mutex<Offers>);

    #[derive(Default)]
    struct Offers {
        pending: VecDeque<Offer>,
        active: Option<Offer>,
    }

    impl Inbox {
        pub(crate) fn receive(&self, args: &[String]) {
            let Some(offer) = offer_from_args(args) else {
                return;
            };
            let mut offers = self.0.lock().expect("browser inbox poisoned");
            offers.pending.retain(Offer::is_live);
            if offers
                .pending
                .iter()
                .chain(&offers.active)
                .any(|entry| entry.id == offer.id)
            {
                return;
            }
            if offers.pending.len() == 8 {
                let _ = offer.finish("declined");
                return;
            }
            offers.pending.push_back(offer);
        }

        pub(crate) fn next(&self) -> Option<IncomingDownload> {
            let mut offers = self.0.lock().expect("browser inbox poisoned");
            if offers.active.as_ref().is_some_and(Offer::is_live) {
                return None;
            }
            offers.pending.retain(Offer::is_live);
            offers.active = offers.pending.pop_front();
            offers.active.as_ref().map(|offer| IncomingDownload {
                url: offer.url.clone(),
                file_name: offer.file_name.clone(),
                total_bytes: offer.total_bytes,
                offer_id: Some(offer.id.clone()),
                expires_at_ms: Some(offer.expires_at_ms),
            })
        }

        pub(crate) fn claim(&self, id: &str) -> Option<Offer> {
            let mut offers = self.0.lock().expect("browser inbox poisoned");
            if offers.active.as_ref().is_some_and(|offer| offer.id == id) {
                return offers.active.take().filter(Offer::is_live);
            }
            None
        }

        pub(crate) fn restore(&self, offer: Offer) {
            let mut offers = self.0.lock().expect("browser inbox poisoned");
            if offers.active.is_none() && offer.is_live() {
                offers.active = Some(offer);
            } else {
                let _ = offer.finish("declined");
            }
        }
    }

    pub(crate) async fn wait_for_transfer(
        engine: &Engine,
        id: &str,
        offer: &Offer,
    ) -> Option<Download> {
        let wait = async {
            while offer.is_live() {
                let download = engine.download(id).ok()?;
                let known_length =
                    offer.total_bytes.is_none() || offer.total_bytes == download.total_bytes;
                match download.state {
                    DownloadState::Completed => return Some(download),
                    DownloadState::Downloading if known_length && download.bytes_written > 0 => {
                        return Some(download)
                    }
                    DownloadState::Failed | DownloadState::Paused | DownloadState::Canceled => {
                        return None
                    }
                    _ => tokio::time::sleep(Duration::from_millis(100)).await,
                }
            }
            None
        };
        tokio::time::timeout(Duration::from_secs(8), wait)
            .await
            .ok()
            .flatten()
    }
}

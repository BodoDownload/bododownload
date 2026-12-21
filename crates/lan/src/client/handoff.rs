//! Resume a peer transfer using its receipt before sending any saved ranges.
use std::time::Duration;

use reqwest::{header::ACCEPT, Method, Response, StatusCode};

use super::{decode_json, Client, JSON_TIMEOUT};
use crate::{routes, LanError, PairedDevice, RemoteDownload};

impl PairedDevice {
    pub async fn send_handoff(
        &self,
        engine: &bododownload_engine::Engine,
        id: &str,
    ) -> Result<RemoteDownload, LanError> {
        if let Some(wait) = engine.waiting_reason() {
            return Err(LanError::InvalidInput(wait.to_owned()));
        }
        let source = engine
            .export_handoff(id)
            .await
            .map_err(|error| match error {
                bododownload_engine::Error::NoResumableProgress => LanError::InvalidInput(
                    "This download has no reusable ranges. Resume it here instead.".into(),
                ),
                other => LanError::Engine(other),
            })?;
        // reqwest starts its response timer when the request starts. Uploads
        // may last much longer than control requests. Watch for stalls instead.
        let client = Client::with_timeout(self, crate::HANDOFF_TIMEOUT)?;
        // A previous upload may have committed before its connection dropped.
        // Older hosts have no receipt endpoint and still accept a single POST.
        let status = client
            .request(Method::POST, routes::HANDOFF_STATUS)
            .header(ACCEPT, "application/json")
            .timeout(JSON_TIMEOUT)
            .body(source.metadata()?)
            .send()
            .await?;
        if let Some(download) = handoff_receipt(status).await? {
            return Ok(download);
        }
        let (progress, mut observed) = tokio::sync::watch::channel(());
        let chunks =
            futures_util::stream::try_unfold((source, progress), |(mut source, progress)| async {
                let chunk = source.next_chunk().await?;
                progress.send_replace(());
                Ok::<_, bododownload_engine::Error>(chunk.map(|chunk| (chunk, (source, progress))))
            });
        let sending = client
            .request(Method::POST, routes::HANDOFF)
            .header(ACCEPT, "application/json")
            .body(reqwest::Body::wrap_stream(chunks))
            .send();
        tokio::pin!(sending);
        let response = loop {
            tokio::select! {
                response = &mut sending => break response?,
                changed = tokio::time::timeout(Duration::from_secs(90), observed.changed()) => {
                    if changed.map_err(|_| LanError::Unavailable)?.is_err() {
                        break tokio::time::timeout(Duration::from_secs(90), sending).await
                            .map_err(|_| LanError::Unavailable)??;
                    }
                }
            }
        };
        tokio::time::timeout(JSON_TIMEOUT, decode_json(response))
            .await
            .map_err(|_| LanError::Unavailable)?
    }
}

async fn handoff_receipt(response: Response) -> Result<Option<RemoteDownload>, LanError> {
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    decode_json(response).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn receipt_falls_back_for_legacy_hosts_but_propagates_access_errors() {
        let response = |status, body: &'static str| {
            axum::http::Response::builder()
                .status(status)
                .body(body)
                .unwrap()
                .into()
        };
        assert!(handoff_receipt(response(404, "")).await.unwrap().is_none());
        assert!(handoff_receipt(response(200, "null"))
            .await
            .unwrap()
            .is_none());
        let denied = response(401, r#"{"code":"unauthorized","message":"Access revoked"}"#);
        assert!(
            matches!(handoff_receipt(denied).await, Err(LanError::Remote(e)) if e.code == "unauthorized")
        );
        assert!(handoff_receipt(response(200, "bad data")).await.is_err());
    }
}

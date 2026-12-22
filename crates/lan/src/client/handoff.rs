//! Resume a peer transfer using its receipt before sending any saved ranges.
use std::{
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::Poll,
    time::Duration,
};

use axum::body::Bytes;
use futures_util::Stream;
use reqwest::{
    header::{HeaderMap, HeaderValue, ACCEPT},
    Method, Response, StatusCode,
};

use super::{decode_json, Client, JSON_TIMEOUT};
use crate::{routes, LanError, PairedDevice, RemoteDownload, HANDOFF_FILE};

type Chunks = dyn Stream<Item = bododownload_engine::Result<Bytes>> + Send;

/// The saved ranges of one upload. Dropping this releases the download at once. The connection
/// keeps its request body until it has closed, and a receiver that stopped reading delays that.
struct Upload(Arc<Mutex<Option<Pin<Box<Chunks>>>>>);

impl Upload {
    fn new(
        chunks: impl Stream<Item = bododownload_engine::Result<Bytes>> + Send + 'static,
    ) -> Self {
        Self(Arc::new(Mutex::new(Some(Box::pin(chunks)))))
    }

    fn body(&self) -> reqwest::Body {
        let chunks = self.0.clone();
        reqwest::Body::wrap_stream(futures_util::stream::poll_fn(move |cx| {
            match chunks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_mut()
            {
                Some(chunks) => chunks.as_mut().poll_next(cx),
                None => Poll::Ready(Some(Err(bododownload_engine::Error::Stopped))),
            }
        }))
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        // Drop the file after the lock. Its reservation locks the queue.
        let chunks = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        drop(chunks);
    }
}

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
        let mut headers = HeaderMap::from_iter([(ACCEPT, "application/json".parse().unwrap())]);
        if let Some(id) = source.file_id() {
            headers.insert(
                HANDOFF_FILE,
                HeaderValue::from_str(id).map_err(|_| LanError::Protocol)?,
            );
        }
        // reqwest starts its response timer when the request starts. Uploads
        // may last much longer than control requests. Watch for stalls instead.
        let client = Client::with_timeout(self, crate::HANDOFF_TIMEOUT)?;
        // A previous upload may have committed before its connection dropped.
        // Older hosts have no receipt endpoint and still accept a single POST.
        let status = client
            .request(Method::POST, routes::HANDOFF_STATUS)
            .headers(headers.clone())
            .timeout(JSON_TIMEOUT)
            .body(source.metadata()?)
            .send()
            .await?;
        if let Some(download) = handoff_receipt(status).await? {
            return Ok(download);
        }
        let (progress, mut observed) = tokio::sync::watch::channel(());
        let upload = Upload::new(futures_util::stream::try_unfold(
            (source, progress),
            |(mut source, progress)| async {
                let chunk = source.next_chunk().await?;
                progress.send_replace(());
                Ok::<_, bododownload_engine::Error>(chunk.map(|chunk| (chunk, (source, progress))))
            },
        ));
        let sending = client
            .request(Method::POST, routes::HANDOFF)
            .headers(headers)
            .body(upload.body())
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

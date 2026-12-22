//! Submit links or paused ranges to a paired receiver. Retain a draft
//! fingerprint so a retry can reuse its original filename and size.
use super::{Network, Result};
use crate::Session;
use bododownload_lan::RemoteRequest;

pub(super) struct Submission {
    draft: u64,
    file_name: Option<String>,
    size_bytes: u64,
}

#[derive(PartialEq, Hash)]
pub(super) struct Draft {
    pub(super) link: String,
    pub(super) name: String,
    pub(super) target: String,
    pub(super) key: String,
}

impl Draft {
    // Match one in-memory retry without retaining a potentially signed URL.
    fn fingerprint(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }

    async fn resolve(&self, client: &bododownload_lan::Client) -> Result<Submission> {
        let (size, file_name) = if self.name.is_empty() {
            let probe = client.probe_download(&self.link).await?;
            (probe.size_bytes, probe.file_name)
        } else {
            (
                client.probe_size(&self.link).await?,
                Some(self.name.clone()),
            )
        };
        let size_bytes = size
            .filter(|n| *n > 0)
            .ok_or("The server did not return a size. Download on this device instead.")?;
        Ok(Submission {
            draft: self.fingerprint(),
            file_name,
            size_bytes,
        })
    }

    pub(super) fn read(s: &Session) -> Self {
        Self {
            link: s.get_link().trim().to_owned(),
            name: s.get_filename().trim().to_owned(),
            target: s.get_target().to_string(),
            key: s.get_request_id().to_string(),
        }
    }
}

pub(super) fn sent(s: &Session, submitted: &Draft) {
    if s.get_request_id() != submitted.key.as_str() {
        return;
    }
    if Draft::read(s) != *submitted {
        s.set_request_id(s.invoke_new_id());
        return;
    }
    s.set_link("".into());
    s.invoke_dismiss();
    s.invoke_tab(false);
}

impl Network {
    pub(super) async fn send(&self, draft: &Draft) -> Result<()> {
        let peer = draft.target.as_str();
        let devices = self.registry.list()?;
        let device = devices
            .iter()
            .find(|d| d.id == peer)
            .ok_or("Select a paired device.")?;
        let (client, _) = self.connected(peer).await?;
        // A timeout can follow a successful admission. Replay the exact same
        // name and size even if the origin has since rotated them.
        let mut unresolved = self.unresolved.lock().await;
        let submission = match unresolved.take().filter(|p| p.draft == draft.fingerprint()) {
            Some(previous) => previous,
            None => draft.resolve(&client).await?,
        };
        let request = RemoteRequest {
            // An edited draft is a new request. The receiver may already have the first.
            request_id: format!("{}-{:016x}", draft.key, draft.fingerprint()),
            url: draft.link.clone(),
            file_name: submission.file_name.clone(),
            size_bytes: submission.size_bytes,
        };
        let result = match client.submit(request).await {
            Ok(last) => self.track(peer, device.name.clone(), last).await,
            Err(e @ bododownload_lan::LanError::Remote(_)) => return Err(e.into()),
            Err(e) => Err(e.into()),
        };
        if result.is_err() && self.registry.paired(peer).is_ok() {
            *unresolved = Some(submission);
        }
        result
    }

    pub(super) async fn handoff(&self, peer: &str, id: &str) -> Result<()> {
        let mut stop = self.stop_sending.subscribe();
        let copy = async {
            self.connected(peer).await?;
            let device = self.registry.paired(peer)?;
            let last = device.send_handoff(&self.engine, id).await?;
            Ok::<_, bododownload_lan::LanError>((device.device_name, last))
        };
        // Dropping the copy releases this download, so it can resume here.
        let (name, last) = tokio::select! {
            copied = copy => copied?,
            _ = async { stop.wait_for(|stop| stop.applies_to(peer)).await.is_ok() } => {
                return Err("Stopped sending. This download stays paused.".into());
            }
        };
        self.track(peer, name, last).await
    }
}

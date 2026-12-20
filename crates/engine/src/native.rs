//! Transport for an OS-owned, whole-file download. The engine still owns
//! scheduling, the journal, validation, staging and publication.
use crate::{
    integrity::Digests, stage_path, store, Control, DownloadState, Engine, Error, Record, Result,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;
use std::{collections::HashMap, path::Path, sync::Arc};
use tokio::sync::watch;
use uuid::Uuid;

/// OS callbacks deliver absolute counters. Coalescing progress keeps slow
/// consumers bounded and permits attaching midway through a task.
#[derive(Clone, Debug)]
pub enum Event {
    Progress { received: u64, total: Option<u64> },
    Complete(Response),
    Interrupted,
    StorageFailure,
    Failed,
}

/// The system must move its temporary file to `<private inbox>/<id>.body`
/// before reporting completion. A URL or suggested filename is never a path.
#[derive(Clone, Debug, Deserialize)]
pub struct Response {
    pub original: String,
    pub url: String,
    pub status: u16,
    pub headers: HashMap<String, String>,
}

pub trait NativeWorker: Send + Sync {
    /// Reconnect to system tasks belonging to eligible queued records only.
    fn connect(&self, inbox: &Path, candidates: &HashMap<String, String>) -> Result<()>;
    fn start(&self, id: &str, url: &str, events: watch::Sender<Option<Event>>) -> Result<()>;
    /// Cancel any outstanding OS work and discard the private delivery.
    fn finish(&self, id: &str);
}

pub(super) struct Lease<'a> {
    worker: &'a dyn NativeWorker,
    id: &'a str,
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.worker.finish(self.id);
    }
}

impl Engine {
    /// Register once during mobile startup, before dispatching the queue.
    pub fn set_native_worker(&self, worker: Arc<dyn NativeWorker>) -> Result<()> {
        let dir = self
            .inner
            .store
            .private_stages
            .as_ref()
            .ok_or(Error::InvalidDirectory)?;
        let inbox = crate::folders::child(dir, "background")?;
        let mut candidates = HashMap::new();
        {
            let queue = self.queue();
            if queue.settings.allows_native_worker() && !queue.settings.queue_held {
                for record in queue.records() {
                    if record.download.state == DownloadState::Queued
                        && record
                            .queue_order
                            .is_some_and(|i| i < queue.settings.max_active)
                        && eligible(record)
                    {
                        candidates.insert(record.download.id.clone(), record.download.url.clone());
                    }
                }
            }
        }
        if self.inner.native.get().is_some() {
            return Err(Error::Worker);
        }
        worker.connect(&inbox, &candidates)?;
        self.inner.native.set(worker).map_err(|_| Error::Worker)
    }
}

fn https(url: &str) -> bool {
    crate::parse_url(url).is_ok_and(|url| url.scheme() == "https")
}

fn eligible(record: &Record) -> bool {
    let download = &record.download;
    record.stage_directory.is_some()
        && record.remote.is_none()
        && record.validator.is_none()
        && !record.preserve_on_resume
        && !record.ready_to_publish
        && !record.removal_pending
        && download.bytes_written == 0
        && download.segments.iter().all(|s| s.written == 0)
        && Uuid::parse_str(&download.id).is_ok_and(|id| id.to_string() == download.id)
        && https(&download.url)
}

impl Response {
    fn validate(&self, requested: &str, size: u64) -> Result<Digests> {
        if self.original != requested || !https(&self.url) {
            return Err(Error::InvalidUrl);
        }
        if self.status != 200 {
            return Err(Error::HttpStatus(self.status));
        }
        let mut headers = HeaderMap::new();
        for (key, value) in &self.headers {
            let name = HeaderName::from_bytes(key.as_bytes()).map_err(|_| Error::InvalidRange)?;
            let value = HeaderValue::from_str(value).map_err(|_| Error::InvalidRange)?;
            if headers.insert(name, value).is_some() {
                return Err(Error::InvalidRange);
            }
        }
        if headers.contains_key("content-range") {
            return Err(Error::InvalidRange);
        }
        if headers
            .get("content-encoding")
            .is_some_and(|v| !v.as_bytes().eq_ignore_ascii_case(b"identity"))
        {
            return Err(Error::UnsupportedEncoding);
        }
        if let Some(value) = headers.get("content-length") {
            if value
                .to_str()
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok())
                != Some(size)
            {
                return Err(Error::UnexpectedLength);
            }
        }
        Digests::from_headers(&headers, true)
    }
}

pub(super) async fn try_run<'a>(
    engine: &'a Engine,
    previous: &'a Record,
    control: &Control,
) -> Result<Option<Lease<'a>>> {
    let Some(worker) = engine.inner.native.get() else {
        return Ok(None);
    };
    let id = &previous.download.id;
    if !eligible(previous) {
        return Ok(None);
    }
    let lease = Lease {
        worker: worker.as_ref(),
        id,
    };
    if !engine.settings().allows_native_worker() {
        return Ok(None);
    }
    let stage = stage_path(previous);
    let inbox = engine
        .inner
        .store
        .private_stages
        .as_ref()
        .ok_or(Error::InvalidDirectory)?
        .join("background");
    let body = inbox.join(format!("{id}.body"));
    // A prior process may have linked the receipt for verification and
    // stopped before publication. Never overwrite any other stage.
    let linked = match tokio::fs::symlink_metadata(&stage).await {
        Ok(meta) if meta.is_file() && same_file::is_same_file(&stage, &body).unwrap_or(false) => {
            true
        }
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    if !body.exists() {
        if let Some(size) = previous.expected_length.or(previous.download.total_bytes) {
            engine.inner.store.check_container_space(size)?;
        }
    }
    {
        let mut queue = engine.queue();
        let index = queue.index(id)?;
        if control.stop.is_cancelled() {
            return Err(Error::Stopped);
        }
        if !queue.settings.allows_native_worker() {
            return Ok(None);
        }
        // Commit the automatic recovery intent before allowing the OS to
        // start. User pause clears it durably, even if termination races us.
        engine.update(&mut queue, index, |record| {
            record.resume_on_open = true;
            record.download.state = DownloadState::Downloading;
        })?;
        let run = queue.running.get_mut(id).ok_or(Error::Stopped)?;
        run.active_streams = 1;
        run.native = true;
    }
    let (send, mut events) = watch::channel(None);
    worker.start(id, &previous.download.url, send)?;
    let response = loop {
        tokio::select! {
            biased;
            _ = control.stop.cancelled() => return Err(Error::Stopped),
            result = events.changed() => {
                result.map_err(|_| Error::Worker)?;
                match events.borrow_and_update().clone() {
                    Some(Event::Complete(response)) => break response,
                    Some(Event::Interrupted) => return Err(Error::Network),
                    Some(Event::StorageFailure) => return Err(Error::Io(std::io::Error::other(
                        "Could not save the background download. Check available storage.",
                    ))),
                    Some(Event::Failed) => return Err(Error::HttpInitialization),
                    Some(Event::Progress { received, total }) => {
                        let mut queue = engine.queue();
                        let index = queue.index(id)?;
                        if let Some(length) = total.filter(|v| *v >= received) {
                            queue.record_mut(index).download.total_bytes = Some(length);
                        }
                        let run = queue.running.get_mut(id).ok_or(Error::Stopped)?;
                        if received < run.received {
                            run.reset_progress(&[]);
                        }
                        run.report(None, received - run.received);
                    }
                    None => {}
                }
            }
        }
    };
    let size = tokio::task::spawn_blocking({
        let body = body.clone();
        move || -> Result<u64> {
            let file = store::open_regular_file(&body)?;
            file.sync_all()?;
            Ok(file.metadata()?.len())
        }
    })
    .await
    .map_err(|_| Error::Worker)??;
    let mut digests = response.validate(&previous.download.url, size)?;
    digests.merge(&previous.digests)?;
    // The complete body is already on disk. Passing its length as a new
    // allocation would wrongly demand twice the free space.
    engine.prepare_transfer(id, control, None, None, false, digests)?;
    if !linked {
        tokio::fs::hard_link(&body, &stage).await?;
    } else if !same_file::is_same_file(&body, &stage)? {
        return Err(Error::InvalidStage);
    }
    let mut queue = engine.queue();
    let index = queue.index(id)?;
    queue.record_mut(index).download.total_bytes = Some(size);
    let run = queue.running.get_mut(id).ok_or(Error::Stopped)?;
    run.native = false;
    run.active_streams = 0;
    run.report(None, size);
    Ok(Some(lease))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AddRequest;
    use std::{path::PathBuf, sync::Mutex, time::Duration};

    const URL: &str = "https://example.org/report.pdf";

    #[derive(Default)]
    struct Session {
        inbox: Mutex<PathBuf>,
        candidates: Mutex<HashMap<String, String>>,
        events: Mutex<Option<watch::Sender<Option<Event>>>>,
        stopped: Mutex<Vec<String>>,
    }
    impl NativeWorker for Session {
        fn connect(&self, inbox: &Path, candidates: &HashMap<String, String>) -> Result<()> {
            *self.inbox.lock().unwrap() = inbox.to_owned();
            *self.candidates.lock().unwrap() = candidates.clone();
            Ok(())
        }
        fn start(&self, _: &str, _: &str, events: watch::Sender<Option<Event>>) -> Result<()> {
            assert!(self.events.lock().unwrap().replace(events).is_none());
            Ok(())
        }
        fn finish(&self, id: &str) {
            self.events.lock().unwrap().take();
            self.stopped.lock().unwrap().push(id.to_owned());
        }
    }

    fn response() -> Response {
        Response {
            original: URL.into(),
            url: URL.into(),
            status: 200,
            headers: HashMap::from([("Content-Length".into(), "3".into())]),
        }
    }
    fn open(root: &Path) -> Engine {
        let files = root.join("files");
        std::fs::create_dir_all(&files).unwrap();
        Engine::open_organized(root.join("state"), &files, true, None).unwrap()
    }

    async fn wait(mut check: impl FnMut() -> bool) {
        tokio::time::timeout(Duration::from_secs(3), async {
            while !check() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    async fn start(root: &Path) -> (Engine, Arc<Session>, String) {
        let engine = open(root);
        let session = Arc::new(Session::default());
        engine.set_native_worker(session.clone()).unwrap();
        let row = engine
            .add(AddRequest {
                url: URL.to_owned(),
                directory: root.join("files").to_string_lossy().into_owned(),
                file_name: None,
                connections: None,
            })
            .await
            .unwrap();
        wait(|| session.events.lock().unwrap().is_some()).await;
        (engine, session, row.id)
    }

    #[test]
    fn only_whole_https_responses_matching_the_request_are_accepted() {
        assert!(response().validate(URL, 3).is_ok());
        assert!(response().validate(URL, 4).is_err());
        assert!(response().validate("https://example.org/other", 3).is_err());
        let mut value = response();
        value.url = "http://example.org/report.pdf".into();
        assert!(value.validate(URL, 3).is_err());
        for (key, value) in [
            ("Content-Encoding", "gzip"),
            ("Content-Range", "bytes 1-3/4"),
            ("Digest", "sha-256=bad"),
        ] {
            let mut res = response();
            res.headers.insert(key.into(), value.into());
            assert!(res.validate(URL, 3).is_err());
        }
        for status in [206, 301, 403, 404, 500] {
            assert!(Response {
                status,
                ..response()
            }
            .validate(URL, 3)
            .is_err());
        }
    }

    #[tokio::test]
    async fn applying_restrictions_immediately_releases_the_os_worker() {
        let temp = tempfile::tempdir().unwrap();
        let (engine, session, id) = start(temp.path()).await;
        engine
            .set_transfer_policy(crate::TransferPolicy {
                wifi_only: true,
                ..Default::default()
            })
            .unwrap();
        wait(|| engine.download(&id).unwrap().state == DownloadState::Queued).await;
        assert_eq!(engine.waiting_reason(), Some("Waiting for Wi-Fi"));
        assert_eq!(session.stopped.lock().unwrap().as_slice(), &[id]);
    }

    #[tokio::test]
    async fn pause_cancels_system_task_and_prevents_recovery() {
        let temp = tempfile::tempdir().unwrap();
        let (engine, session, id) = start(temp.path()).await;
        session
            .events
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send(Some(Event::Progress {
                received: 2,
                total: Some(3),
            }))
            .unwrap();
        wait(|| engine.download(&id).unwrap().bytes_written == 2).await;
        engine.pause(&id).unwrap();
        wait(|| engine.download(&id).unwrap().state == DownloadState::Paused).await;
        assert_eq!(session.stopped.lock().unwrap().as_slice(), &[id.clone()]);
        drop(engine);
        let engine = open(temp.path());
        engine.set_native_worker(session.clone()).unwrap();
        assert!(session.candidates.lock().unwrap().is_empty());
        assert_eq!(engine.download(&id).unwrap().state, DownloadState::Paused);
    }

    #[tokio::test]
    async fn interrupted_native_task_reconnects_and_only_publishes_valid_bodies() {
        for digest in [
            "sha-256=:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=:",
            "sha-256=:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=:",
        ] {
            let before = tempfile::tempdir().unwrap();
            let after = tempfile::tempdir().unwrap();
            let (first, _, id) = start(before.path()).await;
            // Copy only the durable queue to simulate an unclean stop and
            // container relocation while the daemon still has the task.
            std::fs::create_dir_all(after.path().join("state")).unwrap();
            std::fs::copy(
                before.path().join("state/queue.json"),
                after.path().join("state/queue.json"),
            )
            .unwrap();
            first.pause(&id).unwrap();
            wait(|| first.download(&id).unwrap().state == DownloadState::Paused).await;
            let engine = open(after.path());
            let session = Arc::new(Session::default());
            engine.set_native_worker(session.clone()).unwrap();
            assert_eq!(
                session
                    .candidates
                    .lock()
                    .unwrap()
                    .get(&id)
                    .map(String::as_str),
                Some(URL)
            );
            engine.start_queued().unwrap();
            wait(|| session.events.lock().unwrap().is_some()).await;
            let mut res = response();
            res.headers.insert("Content-Digest".into(), digest.into());
            let body = session.inbox.lock().unwrap().join(format!("{id}.body"));
            std::fs::write(body, b"abc").unwrap();
            session
                .events
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .send(Some(Event::Complete(res)))
                .unwrap();
            wait(|| !engine.has_running_transfers()).await;
            let file = after.path().join("files/Documents/report.pdf");
            let row = engine.download(&id).unwrap();
            if digest.contains("AAAA") {
                assert_eq!(row.state, DownloadState::Failed);
                assert!(!file.exists());
            } else {
                assert_eq!(row.state, DownloadState::Completed, "{:?}", row.error);
                assert_eq!(std::fs::read(file).unwrap(), b"abc");
            }
        }
    }
}

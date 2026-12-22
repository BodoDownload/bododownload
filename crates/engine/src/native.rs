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
    /// Only a foreground session can expect timely progress callbacks.
    fn foreground(&self) -> watch::Receiver<bool>;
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
        if self.inner.native.get().is_some() {
            return Err(Error::Worker);
        }
        // Use the scheduler's ordering. A restored queue may have gaps in its
        // persisted positions after earlier jobs have already left the queue.
        let pending: Vec<_> = {
            let queue = self.queue();
            if queue.settings.allows_native_worker() && !queue.settings.queue_held {
                queue
                    .waiting_indices()
                    .into_iter()
                    .take(queue.settings.max_active)
                    .map(|index| &queue.records()[index])
                    .filter(|record| eligible(record))
                    .map(|record| {
                        (
                            record.download.id.clone(),
                            record.download.url.clone(),
                            stage_path(record),
                        )
                    })
                    .collect()
            } else {
                Vec::new()
            }
        };
        // Inspect only the bounded set of restored jobs, before Foundation
        // can race us by delivering a new completed body for the same UUID.
        // One unreadable delivery must not prevent other jobs from starting.
        let mut candidates = HashMap::new();
        for (id, url, stage) in pending {
            if recover_delivery(&inbox, &stage, &id, &url).is_ok() {
                candidates.insert(id, url);
            }
        }
        worker.connect(&inbox, &candidates)?;
        self.inner.native.set(worker).map_err(|_| Error::Worker)
    }
}

/// A crash or incomplete container restore can leave one half of a delivery.
/// Never mistake it for a finished request or let it suppress a new GET.
fn recover_delivery(inbox: &Path, stage: &Path, id: &str, url: &str) -> Result<()> {
    let receipt = inbox.join(format!("{id}.json"));
    let body = inbox.join(format!("{id}.body"));
    let read = |path: &Path| match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    };
    let meta = read(&receipt)?;
    let file = read(&body)?;
    if let (Some(meta), Some(file)) = (&meta, &file) {
        if meta.is_file() && file.is_file() {
            let result =
                serde_json::from_reader::<_, Response>(store::open_regular_file(&receipt)?);
            match result {
                Ok(response)
                    if matches!(
                        response.validate(url, file.len()),
                        Ok(_) | Err(Error::HttpStatus(_))
                    ) =>
                {
                    return Ok(())
                }
                Err(error) if error.is_io() => return Err(error.into()),
                _ => {}
            }
        }
    }
    if meta.is_some() {
        std::fs::remove_file(receipt)?;
    }
    if let Some(file) = file {
        // Only remove a verification link to this exact receipt. A different
        // stage is owned by the HTTP worker and must remain untouched.
        if file.is_file()
            && read(stage)?.is_some_and(|s| s.is_file())
            && same_file::is_same_file(stage, &body)?
        {
            std::fs::remove_file(stage)?;
        }
        std::fs::remove_file(body)?;
    }
    Ok(())
}

fn https(url: &str) -> bool {
    crate::parse_url(url).is_ok_and(|url| url.scheme() == "https")
}

/// The system worker re-encodes characters that URLs should escape but servers accept, and
/// that breaks signed links. Leave those to the HTTP worker, which sends them unchanged.
pub(super) fn https_verbatim(url: &str) -> bool {
    let escaped = |rest: &str| {
        rest.as_bytes()
            .get(..2)
            .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
    };
    https(url)
        && url.char_indices().all(|(at, c)| match c {
            '%' => escaped(&url[at + 1..]),
            _ => c.is_ascii_alphanumeric() || "-._~:/?#@!$&'()*+,;=".contains(c),
        })
}

fn eligible(record: &Record) -> bool {
    let download = &record.download;
    record.stage_directory.is_some()
        && record.remote.is_none()
        && record.validator.is_none()
        && record.sequential_source.is_none()
        && !record.preserve_on_resume
        && !record.ready_to_publish
        && !record.removal_pending
        && download.bytes_written == 0
        && download.segments.iter().all(|s| s.written == 0)
        && Uuid::parse_str(&download.id).is_ok_and(|id| id.to_string() == download.id)
        && https_verbatim(&download.url)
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
                .map(str::trim)
                .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|s| s.parse::<u64>().ok())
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
    let mut active = worker.foreground();
    worker.start(id, &previous.download.url, send)?;
    // Unlike direct HTTP, background sessions can legitimately stay silent
    // while iOS schedules the transfer or suspends our process. Reset the
    // foreground read deadline whenever the scene returns or bytes advance.
    let idle = tokio::time::sleep(crate::READ_TIMEOUT);
    tokio::pin!(idle);
    let response = loop {
        tokio::select! {
            biased;
            _ = control.stop.cancelled() => return Err(Error::Stopped),
            result = active.changed() => {
                result.map_err(|_| Error::Worker)?;
                idle.as_mut().reset(tokio::time::Instant::now() + crate::READ_TIMEOUT);
            }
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
                        if received != run.received {
                            idle.as_mut().reset(tokio::time::Instant::now() + crate::READ_TIMEOUT);
                        }
                        if received < run.received {
                            run.reset_progress(&[]);
                        }
                        run.report(None, received - run.received);
                    }
                    None => {}
                }
            }
            _ = &mut idle, if *active.borrow() => return Err(Error::Timeout),
        }
    };
    if let Some(run) = engine.queue().running.get_mut(id) {
        run.arrived = true;
    }
    let size = tokio::task::spawn_blocking({
        let body = body.clone();
        move || store::sync_received_file(&body)
    })
    .await
    .map_err(|_| Error::Worker)??;
    let mut digests = response.validate(&previous.download.url, size)?;
    // An earlier HTTP attempt may have seen a different representation at
    // this URL. Only a linked verification stage proves we have the same body.
    if linked {
        digests.merge(&previous.digests)?;
    }
    // The complete body is already on disk. Passing its length as a new
    // allocation would wrongly demand twice the free space.
    engine.prepare_transfer(id, control, crate::Body::Native, None, digests)?;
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
        active: watch::Sender<bool>,
        inbox: Mutex<PathBuf>,
        candidates: Mutex<HashMap<String, String>>,
        events: Mutex<Option<watch::Sender<Option<Event>>>>,
        stopped: Mutex<Vec<String>>,
    }
    impl NativeWorker for Session {
        fn foreground(&self) -> watch::Receiver<bool> {
            self.active.subscribe()
        }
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

    #[test]
    fn links_the_system_would_rewrite_stay_with_http() {
        for url in [
            URL,
            "https://example.org/a%20b/c;d=1,2?q=x+y&sig=a%2Fb~!$'()*:@-._#part",
        ] {
            assert!(https_verbatim(url), "{url}");
        }
        for url in [
            "https://example.org/[Group]%20Show.mkv",
            "https://example.org/file?sig=a|b",
            "https://example.org/a?x[]=1",
            "https://example.org/a?q={b}",
            "https://example.org/100%",
            "https://example.org/a%2",
            "https://example.org/a%zz",
            "http://example.org/a",
        ] {
            assert!(!https_verbatim(url), "{url}");
        }
    }

    #[tokio::test]
    async fn previous_sequential_identity_stays_with_http() {
        let temp = tempfile::tempdir().unwrap();
        let (engine, _, id) = start(temp.path()).await;
        let mut record = engine.queue().records()[0].clone();
        assert!(eligible(&record));
        record.sequential_source = Some(crate::model::ChecksumSource {
            resource: URL.into(),
            etag: "\"previous\"".into(),
        });
        assert!(!eligible(&record));
        engine.pause(&id).unwrap();
        wait(|| !engine.has_running_transfers()).await;
    }

    #[tokio::test]
    async fn the_os_worker_keeps_its_progress_while_the_device_is_offline() {
        let temp = tempfile::tempdir().unwrap();
        let (engine, session, id) = start(temp.path()).await;
        for online in [false, true] {
            engine
                .set_conditions(crate::Conditions {
                    online: Some(online),
                    ..Default::default()
                })
                .unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
            assert!(engine.has_running_transfers());
            assert!(session.stopped.lock().unwrap().is_empty());
        }
        engine.pause(&id).unwrap();
        wait(|| !engine.has_running_transfers()).await;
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
            let mut journal: serde_json::Value = serde_json::from_slice(
                &std::fs::read(before.path().join("state/queue.json")).unwrap(),
            )
            .unwrap();
            // The previous attempt had a checksum, but no validator.
            journal["downloads"][0]["digests"] = serde_json::json!({"sha256": vec![1u8; 32]});
            std::fs::write(
                after.path().join("state/queue.json"),
                serde_json::to_vec(&journal).unwrap(),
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
                assert_eq!(row.error, Some(Error::DigestMismatch.to_string()));
                assert_eq!(row.state, DownloadState::Failed);
                assert!(!file.exists());
            } else {
                assert_eq!(row.state, DownloadState::Completed, "{:?}", row.error);
                assert_eq!(std::fs::read(file).unwrap(), b"abc");
            }
        }
    }

    #[tokio::test]
    async fn stale_private_receipts_do_not_poison_recovery() {
        let before = tempfile::tempdir().unwrap();
        let (first, _, id) = start(before.path()).await;
        let mut journal: serde_json::Value =
            serde_json::from_slice(&std::fs::read(before.path().join("state/queue.json")).unwrap())
                .unwrap();
        // Removing earlier jobs can leave a sparse queue with this row first.
        let row = &mut journal["downloads"][0];
        row["download"]["state"] = "queued".into();
        row["resume_on_open"] = false.into();
        row["queue_order"] = 42.into();
        let journal = serde_json::to_vec(&journal).unwrap();
        first.pause(&id).unwrap();
        wait(|| !first.has_running_transfers()).await;
        let good = serde_json::to_vec(&serde_json::json!({
            "status": 200, "original": URL, "url": URL, "headers": {"Content-Length": "3"}
        }))
        .unwrap();
        for (receipt, contents, keep) in [
            (good.as_slice(), None, false),
            (b"{".as_slice(), Some(b"abc".as_slice()), false),
            (good.as_slice(), Some(b"ab".as_slice()), false),
            (good.as_slice(), Some(b"abc".as_slice()), true),
        ] {
            let after = tempfile::tempdir().unwrap();
            let state = after.path().join("state");
            let inbox = state.join("downloads/background");
            std::fs::create_dir_all(&inbox).unwrap();
            std::fs::write(state.join("queue.json"), &journal).unwrap();
            let meta = inbox.join(format!("{id}.json"));
            let body = inbox.join(format!("{id}.body"));
            std::fs::write(&meta, receipt).unwrap();
            if let Some(contents) = contents {
                std::fs::write(&body, contents).unwrap();
            }
            let stage = state
                .join("downloads")
                .join(format!(".bododownload-{id}.part"));
            if body.exists() {
                std::fs::hard_link(&body, &stage).unwrap();
            } else {
                std::fs::write(&stage, b"private stage").unwrap();
            }
            let engine = open(after.path());
            let session = Arc::new(Session::default());
            engine.set_native_worker(session.clone()).unwrap();
            assert_eq!(stage.exists(), keep || contents.is_none());
            assert_eq!(meta.exists(), keep);
            assert_eq!(body.exists(), keep);
            assert!(session.candidates.lock().unwrap().contains_key(&id));
        }
    }

    #[test]
    fn invalid_signed_content_length_never_validates_as_an_unsigned_size() {
        let mut res = response();
        res.headers.insert("Content-Length".into(), "+3".into());
        assert!(matches!(res.validate(URL, 3), Err(Error::UnexpectedLength)));
    }

    #[tokio::test]
    async fn foreground_timeout_excludes_suspension_and_resets_on_progress() {
        let temp = tempfile::tempdir().unwrap();
        let (engine, session, id) = start(temp.path()).await;
        tokio::time::pause();
        tokio::time::advance(crate::READ_TIMEOUT * 8).await;
        assert!(engine.has_running_transfers());
        session.active.send_replace(true);
        tokio::task::yield_now().await;
        tokio::time::advance(crate::READ_TIMEOUT - Duration::from_secs(1)).await;
        session
            .events
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send(Some(Event::Progress {
                received: 1,
                total: Some(3),
            }))
            .unwrap();
        wait(|| engine.download(&id).unwrap().bytes_written == 1).await;
        tokio::time::advance(Duration::from_secs(2)).await;
        assert!(engine.has_running_transfers());
        session.active.send_replace(false);
        tokio::task::yield_now().await;
        tokio::time::advance(crate::READ_TIMEOUT * 8).await;
        assert!(engine.has_running_transfers());
        session.active.send_replace(true);
        tokio::task::yield_now().await;
        tokio::time::advance(crate::READ_TIMEOUT + Duration::from_secs(1)).await;
        wait(|| !engine.has_running_transfers()).await;
        assert_eq!(
            engine.download(&id).unwrap().error,
            Some(Error::Timeout.to_string())
        );
        assert_eq!(session.stopped.lock().unwrap().as_slice(), &[id]);
    }

    #[tokio::test]
    async fn canceled_attempt_cannot_publish_or_receive_a_late_completion() {
        let temp = tempfile::tempdir().unwrap();
        let (engine, session, id) = start(temp.path()).await;
        let old = session.events.lock().unwrap().clone().unwrap();
        assert!(engine.uses_background_for_link(URL));
        assert!(!engine.uses_background_for_link("http://example.invalid/"));
        assert!(!engine.uses_background_for_link("https://example.org/[1].pdf"));
        old.send(Some(Event::Progress {
            received: 2,
            total: Some(3),
        }))
        .unwrap();
        wait(|| engine.transfer_activity(&id).unwrap().pause_would_restart).await;
        assert!(matches!(
            engine.pause_checked(&id, false),
            Err(Error::PauseWouldRestart)
        ));
        assert_eq!(
            engine.download(&id).unwrap().state,
            DownloadState::Downloading
        );
        engine.pause_checked(&id, true).unwrap();
        wait(|| !engine.has_running_transfers()).await;
        engine.resume(&id).unwrap();
        wait(|| session.events.lock().unwrap().is_some()).await;
        assert!(old.send(Some(Event::Complete(response()))).is_err());
        let current = session.events.lock().unwrap().clone().unwrap();
        engine.cancel(&id).unwrap();
        wait(|| !engine.has_running_transfers()).await;
        assert!(current.send(Some(Event::Complete(response()))).is_err());
        assert_eq!(engine.download(&id).unwrap().state, DownloadState::Canceled);
        assert!(!temp.path().join("files/Documents/report.pdf").exists());
        drop(engine);
        let again = open(temp.path());
        again.set_native_worker(session.clone()).unwrap();
        assert!(session.candidates.lock().unwrap().is_empty());
    }
}

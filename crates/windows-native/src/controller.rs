use bododownload_engine::{
    AddRequest, Download, DownloadState, Engine, Error, Settings, TransferEnded,
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    path::PathBuf,
    time::{Duration, Instant},
};
use tokio::{
    runtime::{Builder, Handle, Runtime},
    sync::{broadcast, watch},
    task::{JoinError, JoinSet},
};

type CommandResult = Result<(), Error>;

/// Owned by the window thread. The engine runs transfers independently of the
/// command tasks, so a slow link preview never holds up Pause or Cancel.
pub struct Controller {
    engine: Engine,
    output: String,
    commands: RefCell<JoinSet<CommandResult>>,
    errors: RefCell<VecDeque<String>>,
    events: RefCell<broadcast::Receiver<TransferEnded>>,
    closing: watch::Sender<bool>,
    handle: Handle,
    // Only the standalone harness owns a runtime. The installed app and
    // queued workers share one runtime even after this view goes away.
    runtime: Option<Runtime>,
}

impl Controller {
    pub fn open(state: PathBuf, output: PathBuf) -> Result<Self, String> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let engine = Engine::open(state).map_err(|e| e.to_string())?;
        let mut controller = Self::attach(engine, runtime.handle().clone(), output)?;
        controller.runtime = Some(runtime);
        let _guard = controller.handle.enter();
        controller
            .engine
            .start_queued()
            .map_err(|e| e.to_string())?;
        drop(_guard);
        Ok(controller)
    }

    pub fn attach(engine: Engine, handle: Handle, output: PathBuf) -> Result<Self, String> {
        std::fs::create_dir_all(&output).map_err(|e| e.to_string())?;
        let output = output
            .into_os_string()
            .into_string()
            .map_err(|_| Error::InvalidDirectory.to_string())?;
        let events = engine.transfer_events();
        Ok(Self {
            engine,
            output,
            commands: RefCell::new(JoinSet::new()),
            errors: RefCell::default(),
            events: RefCell::new(events),
            closing: watch::channel(false).0,
            handle,
            runtime: None,
        })
    }

    pub fn list(&self) -> Vec<Download> {
        self.engine.list()
    }

    fn submit(&self, command: impl std::future::Future<Output = CommandResult> + Send + 'static) {
        if !*self.closing.borrow() {
            self.commands.borrow_mut().spawn_on(command, &self.handle);
        }
    }

    pub fn settings(&self) -> Settings {
        self.engine.settings()
    }

    pub fn change_limit(&self, delta: isize) {
        let engine = self.engine.clone();
        self.submit(async move {
            let limit = engine
                .settings()
                .max_active
                .saturating_add_signed(delta)
                .clamp(1, 20);
            engine.set_max_active(limit).map(|_| ())
        });
    }

    pub fn apply_to(&self, ids: Vec<String>, pause: bool) {
        let engine = self.engine.clone();
        self.submit(async move {
            let mut outcome = Ok(());
            for id in ids {
                let Ok(item) = engine.download(&id) else {
                    continue;
                };
                use DownloadState::*;
                let result = match (pause, item.state) {
                    (true, Preparing | Downloading | Queued) => engine.pause(&id),
                    (false, Paused | Failed) => engine.resume(&id),
                    _ => continue,
                };
                if let Err(e) = result {
                    outcome = Err(e);
                }
            }
            outcome
        });
    }

    #[cfg(test)]
    pub fn add(&self, url: String) {
        self.add_with_limit(url, None);
    }

    pub fn add_with_limit(&self, url: String, connections: Option<usize>) {
        let engine = self.engine.clone();
        let directory = self.output.clone();
        let mut closing = self.closing.subscribe();
        self.submit(async move {
            let url = url.trim().to_owned();
            // The engine reuses a verified range preview. A server may refuse
            // the preview but accept a normal download, so retain URL fallback.
            let file_name = tokio::select! {
                biased;
                _ = closing.changed() => None,
                preview = engine.probe_link(&url) => preview.ok().map(|p| p.file_name),
            };
            drop(closing);
            engine
                .add(AddRequest {
                    url,
                    directory,
                    file_name,
                    connections,
                })
                .await?;
            Ok(())
        });
    }

    pub fn cancel(&self, id: &str) {
        let engine = self.engine.clone();
        let id = id.to_owned();
        self.submit(async move {
            engine.cancel(&id)?;
            Ok(())
        });
    }

    fn record(&self, result: Result<CommandResult, JoinError>) {
        match result {
            Ok(Ok(())) => {}
            Ok(Err(e)) => self.errors.borrow_mut().push_back(e.to_string()),
            Err(_) => self
                .errors
                .borrow_mut()
                .push_back(Error::Worker.to_string()),
        }
    }

    fn collect(&self) {
        let mut commands = self.commands.borrow_mut();
        while let Some(result) = commands.try_join_next() {
            self.record(result);
        }
    }

    pub fn poll(&self) -> Option<String> {
        self.collect();
        let mut errors = self.errors.borrow_mut();
        let mut events = self.events.borrow_mut();
        loop {
            match events.try_recv() {
                Ok(event) if event.state == DownloadState::Failed => {
                    if let Ok(item) = self.engine.download(&event.id) {
                        if let Some(error) = item.error {
                            errors.push_back(format!("{} — {error}", item.file_name));
                        }
                    }
                }
                Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
        errors.pop_front()
    }

    pub fn adding(&self) -> bool {
        // Only link previews subscribe, for exactly the life of the probe.
        self.closing.receiver_count() != 0
    }

    pub fn busy(&self) -> bool {
        self.collect();
        !self.commands.borrow().is_empty() || self.engine.has_transfer_work()
    }

    pub fn try_shutdown(&self) -> Result<(), String> {
        if *self.closing.borrow() {
            return Ok(());
        }
        if self.runtime.is_none() {
            // Finish accepted commands before the host takes its shutdown snapshot.
            // The host owns any active transfers, including browser and LAN adds.
            self.closing.send_replace(true);
            self.drain();
            if let Some(error) = self.poll() {
                self.closing.send_replace(false);
                return Err(error);
            }
            return Ok(());
        }
        // Keep queued items from launching as the running items stop. An
        // accepted Add still reaches the queue even if its preview was pending.
        self.engine.suspend_dispatch();
        self.closing.send_replace(true);
        let result = self.pause_before_exit();
        if result.is_err() {
            // The window stays open. Restore the normal command path and
            // allow queued work to run while the user resolves the error.
            self.closing.send_replace(false);
            let _guard = self.handle.enter();
            self.engine.resume_dispatch();
        }
        result
    }

    fn drain(&self) {
        self.handle.block_on(async {
            let mut commands = self.commands.take();
            while let Some(result) = commands.join_next().await {
                self.record(result);
            }
        });
    }

    fn pause_before_exit(&self) -> Result<(), String> {
        self.drain();
        let mut stopping = Vec::new();
        for item in self.engine.list() {
            match item.state {
                DownloadState::Queued | DownloadState::Preparing | DownloadState::Downloading => {
                    // On a save failure the engine rolls back the pause and
                    // never signals its worker. Waiting for it would hang.
                    match self.engine.pause(&item.id) {
                        Ok(_) | Err(Error::InvalidState(_)) => {}
                        Err(e) => return Err(format!("Couldn’t pause {}. {e}", item.file_name)),
                    }
                }
                DownloadState::Pausing | DownloadState::Finalizing => {}
                _ => continue,
            }
            stopping.push(item.id);
        }
        // A visible Pausing or Canceled state can still own a staging handle.
        // Finalizing is not interruptible and must finish publishing.
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.engine.has_running_transfers() {
            if Instant::now() >= deadline {
                return Err("BodoDownload is still saving your files. Please try closing it again in a moment.".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // Surface failures from commands or final publication once. A pause
        // can also complete with an error on the saved item itself.
        if let Some(error) = self.poll() {
            return Err(error);
        }
        for id in stopping {
            if let Ok(item) = self.engine.download(&id) {
                if let Some(error) = item.error {
                    return Err(format!("{} — {error}", item.file_name));
                }
            }
        }
        Ok(())
    }

    pub fn shutdown(&self) {
        if let Err(error) = self.try_shutdown() {
            // Final cleanup after the window is gone cannot ask for a retry.
            if self.runtime.is_some() {
                self.engine.suspend_dispatch();
            }
            self.closing.send_replace(true);
            self.errors.borrow_mut().push_front(error);
        }
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::{TcpListener, TcpStream},
    };

    const SIZE: usize = 1024 * 1024;

    fn wait_for<T>(mut check: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(value) = check() {
                return value;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for controller"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The test owns both sides of the transfer. Holding the body socket open
    /// stops progress at a known byte boundary without any timing assumptions.
    fn request(listener: &TcpListener) -> (TcpStream, String) {
        let socket = wait_for(|| match listener.accept() {
            Ok((socket, _)) => Some(socket),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => None,
            Err(e) => panic!("{e}"),
        });
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let headers = BufReader::new(&socket)
            .lines()
            .map(|line| line.unwrap().to_ascii_lowercase())
            .take_while(|line| !line.is_empty())
            .collect::<Vec<_>>();
        let range = headers
            .iter()
            .find_map(|line| line.strip_prefix("range: bytes="))
            .unwrap();
        (socket, range.to_owned())
    }

    fn serve(listener: &TcpListener, start: usize, end: usize, body: &[u8]) -> TcpStream {
        let (mut socket, range) = request(listener);
        assert_eq!(range, format!("{start}-{end}"));
        write!(
            socket,
            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\n\
            Content-Range: bytes {start}-{end}/{SIZE}\r\nETag: \"fixture\"\r\n\
            Content-Disposition: attachment; filename=fixture.bin\r\nConnection: close\r\n\r\n",
            end - start + 1
        )
        .unwrap();
        socket.write_all(body).unwrap();
        socket
    }

    #[test]
    fn host_queue_survives_closing_native_view() {
        let root = tempfile::tempdir().unwrap();
        let runtime = Runtime::new().unwrap();
        let engine = Engine::open(root.path().join("state")).unwrap();
        let app = Controller::attach(
            engine.clone(),
            runtime.handle().clone(),
            root.path().join("out"),
        )
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        app.change_limit(-1);
        app.add_with_limit(
            format!("http://{}/file", listener.local_addr().unwrap()),
            Some(1),
        );
        drop(serve(&listener, 0, 0, &[1]));
        let mut socket = serve(&listener, 0, SIZE - 1, &[1; 8192]);
        wait_for(|| (app.settings().max_active == 2 && !app.list().is_empty()).then_some(()));
        app.try_shutdown().unwrap();
        drop(app);
        socket.write_all(&vec![2; SIZE - 8192]).unwrap();
        drop(socket);
        wait_for(|| (engine.list()[0].state == DownloadState::Completed).then_some(()));
        assert_eq!(
            std::fs::metadata(root.path().join("out/fixture.bin"))
                .unwrap()
                .len(),
            SIZE as u64
        );
    }

    #[test]
    fn paused_transfer_resumes_only_the_remaining_bytes() {
        let root = tempfile::tempdir().unwrap();
        let output = root.path().join("downloads");
        let app = Controller::open(root.path().join("state"), output.clone()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let body: Vec<_> = (0..SIZE).map(|i| (i % 251) as u8).collect();
        app.add(format!("http://{}/file", listener.local_addr().unwrap()));
        assert!(app.busy());
        drop(serve(&listener, 0, 0, &body[..1]));
        let partial = serve(&listener, 0, SIZE - 1, &body[..SIZE / 2]);
        let item = wait_for(|| app.list().into_iter().find(|d| d.bytes_written > 0));
        app.apply_to(vec![item.id.clone()], true);
        wait_for(|| (!app.busy()).then_some(()));
        let paused = app.list().remove(0);
        assert_eq!(paused.state, DownloadState::Paused);
        assert_eq!(paused.file_name, "fixture.bin");
        assert!(!output.join("fixture.bin").exists());
        drop(partial);

        app.apply_to(vec![item.id.clone()], false);
        drop(serve(&listener, 0, 0, &body[..1]));
        let offset = paused.bytes_written as usize;
        assert!((1..SIZE).contains(&offset));
        drop(serve(&listener, offset, SIZE - 1, &body[offset..]));
        wait_for(|| (!app.busy()).then_some(()));
        assert_eq!(app.list()[0].state, DownloadState::Completed);
        assert_eq!(std::fs::read(output.join("fixture.bin")).unwrap(), body);
        assert_eq!(app.poll(), None);
    }

    #[test]
    fn shutdown_persists_active_queued_and_pending_adds_as_paused() {
        let root = tempfile::tempdir().unwrap();
        let open = || Controller::open(root.path().join("state"), root.path().join("out")).unwrap();
        let app = open();
        app.engine.set_max_active(1).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        app.add(format!("{base}/running"));
        drop(serve(&listener, 0, 0, &[1]));
        let _body = serve(&listener, 0, SIZE - 1, &[1; 1024]);
        app.add(format!("{base}/queued"));
        drop(serve(&listener, 0, 0, &[2]));
        wait_for(|| {
            app.list()
                .into_iter()
                .find(|d| d.state == DownloadState::Queued)
        });
        app.add(format!("{base}/pending"));
        let _pending = request(&listener);
        assert!(app.adding());
        app.shutdown();
        assert!(!app.adding());
        assert!(!app.busy());
        assert_eq!(app.poll(), None);
        drop(app);

        let reopened = open();
        let items = reopened.list();
        assert_eq!(items.len(), 3);
        assert!(items.iter().all(|d| d.state == DownloadState::Paused));
        reopened.cancel(&items[0].id);
        assert!(!reopened.adding());
        wait_for(|| (!reopened.busy()).then_some(()));
        assert_eq!(reopened.list()[0].state, DownloadState::Canceled);
        assert_eq!(reopened.poll(), None);
    }

    #[test]
    fn failed_pause_keeps_the_window_usable_and_close_can_be_retried() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let app = Controller::open(state.clone(), root.path().join("out")).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        app.add(format!("{base}/running"));
        drop(serve(&listener, 0, 0, &[1]));
        let _body = serve(&listener, 0, SIZE - 1, &[1; 1024]);
        assert!(!app.adding());

        // Force the atomic queue replacement to fail even on elevated CI
        // runners, with the body still blocked and the old journal intact.
        let target = state.join("queue.json");
        let saved = state.join("saved.json");
        std::fs::rename(&target, &saved).unwrap();
        std::fs::create_dir(&target).unwrap();
        let error = app.try_shutdown().unwrap_err();
        assert!(error.contains("fixture.bin"), "{error}");
        assert!(app.busy());
        std::fs::remove_dir(&target).unwrap();
        std::fs::rename(&saved, &target).unwrap();

        let id = app.list()[0].id.clone();
        app.apply_to(vec![id.clone()], true);
        assert!(!app.adding());
        wait_for(|| (!app.busy()).then_some(()));
        assert_eq!(app.list()[0].state, DownloadState::Paused);
        app.apply_to(vec![id], false);
        let _probe = request(&listener);
        // The new probe proves both dispatch and command submission resumed.
        app.try_shutdown().unwrap();
        assert!(!app.busy());
        assert_eq!(app.list()[0].state, DownloadState::Paused);
        app.try_shutdown().unwrap();
    }

    #[test]
    fn failed_transfer_reports_one_error_after_preview_fallback() {
        let root = tempfile::tempdir().unwrap();
        let app = Controller::open(root.path().join("state"), root.path().join("out")).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        app.add(format!(
            "http://{}/missing.bin",
            listener.local_addr().unwrap()
        ));
        for _ in 0..2 {
            let (mut socket, _) = request(&listener);
            socket
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
        }
        wait_for(|| (!app.busy()).then_some(()));
        assert_eq!(app.list()[0].state, DownloadState::Failed);
        let error = app.poll().unwrap();
        assert!(error.contains("missing.bin") && error.contains("404"));
        assert_eq!(app.poll(), None);
    }

    #[test]
    fn command_errors_are_reported_once() {
        let root = tempfile::tempdir().unwrap();
        let app = Controller::open(root.path().join("state"), root.path().join("out")).unwrap();
        app.add("file:///bad".into());
        wait_for(|| (!app.busy()).then_some(()));
        assert_eq!(app.poll(), Some(Error::InvalidUrl.to_string()));
        assert_eq!(app.poll(), None);
        assert!(app.list().is_empty());
    }
}

//! The engine already grants exactly one process the queue lock. Route
//! control commands to that process via atomic files in the private state
//! directory. There is no listener, background service or second writer.
//! Every run has a fresh ID so a crashed command cannot replay on restart.
use crate::{args::Request, output::Row};
use anyhow::{bail, Context, Result};
use bododownload_engine::{Download, Engine, Error};
use std::{
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;
use uuid::Uuid;

impl Request {
    pub fn apply(&self, engine: &Engine) -> Result<Vec<Row>> {
        let item: Download = match self {
            Self::List => return Ok(engine.list().into_iter().map(Row::from).collect()),
            Self::Status { id } => engine.download(id)?,
            Self::Pause {
                id,
                discard_progress,
            } => match engine.pause_checked(id, *discard_progress) {
                Err(Error::PauseWouldRestart) => bail!(
                    "The server cannot resume this file, so pausing would start it over. Add --discard-progress to pause anyway."
                ),
                result => result?,
            },
            Self::Resume { id } => engine.resume(id)?,
            Self::Cancel { id } => engine.cancel(id)?,
        };
        Ok(vec![item.into()])
    }
}

type Reply = Result<Vec<Row>, String>;

pub struct Owner {
    directory: PathBuf,
    prefix: String,
}

impl Owner {
    pub fn listen(root: &Path) -> Result<Self> {
        let directory = root.join("control");
        let session = Uuid::new_v4().to_string();
        let mut marker = NamedTempFile::new_in(&directory)?;
        std::io::Write::write_all(&mut marker, session.as_bytes())?;
        marker.persist(directory.join("owner"))?;
        Ok(Self {
            directory,
            prefix: format!("{session}-"),
        })
    }

    /// Nothing that goes wrong with a request may interrupt the transfers. Its sender
    /// gives up after a few seconds.
    pub fn service(&self, mut apply: impl FnMut(Request) -> Result<Vec<Row>>) {
        let Ok(entries) = fs::read_dir(&self.directory) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(token) = name
                .to_str()
                .and_then(|s| s.strip_prefix(&self.prefix))
                .and_then(|s| s.strip_suffix(".request"))
            else {
                continue;
            };
            if Uuid::parse_str(token).is_err() || !entry.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let path = entry.path();
            // Only accept small, typed control messages. The response path is
            // derived locally, never from the supplied JSON.
            let Ok(file) = fs::File::open(&path) else {
                continue;
            };
            let mut data = Vec::new();
            if file.take(4097).read_to_end(&mut data).is_err() {
                continue;
            }
            if fs::remove_file(&path).is_err() {
                continue;
            }
            if data.len() > 4096 {
                continue;
            }
            let Ok(request) = serde_json::from_slice(&data) else {
                continue;
            };
            let reply: Reply = apply(request).map_err(|e| e.to_string());
            let _ = self.reply(&path.with_extension("reply"), &reply);
        }
    }

    fn reply(&self, path: &Path, reply: &Reply) -> Result<()> {
        let mut temp = NamedTempFile::new_in(&self.directory)?;
        serde_json::to_writer(&mut temp, reply)?;
        for _ in 0..10 {
            match temp.persist_noclobber(path) {
                // Windows refuses while a scanner has the new file open.
                Err(error) if error.error.kind() == ErrorKind::PermissionDenied => {
                    temp = error.file;
                    std::thread::sleep(Duration::from_millis(10));
                }
                result => return result.map(drop).map_err(Into::into),
            }
        }
        Ok(())
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.directory.join("owner"));
    }
}

/// Open the queue, or return nothing when a transfer owns it. Other commands only hold it
/// for a moment, so wait for those.
pub async fn open(
    root: &Path,
    open: impl Fn() -> bododownload_engine::Result<Engine>,
) -> Result<Option<Engine>> {
    let owner = root.join("control").join("owner");
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match open() {
            Ok(engine) => {
                // Holding the queue proves that whoever wrote this is gone.
                let _ = fs::remove_file(owner);
                return Ok(Some(engine));
            }
            Err(Error::QueueInUse) if owner.exists() => return Ok(None),
            Err(Error::QueueInUse) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

pub async fn send(root: &Path, request: Request) -> Result<Vec<Row>> {
    let dir = root.join("control");
    let owner =
        fs::read_to_string(dir.join("owner")).context("The queue is busy. Try again shortly.")?;
    let owner = Uuid::parse_str(&owner)?;
    let path = dir.join(format!("{owner}-{}.request", Uuid::new_v4()));
    let mut file = NamedTempFile::new_in(&dir)?;
    serde_json::to_writer(&mut file, &request)?;
    anyhow::ensure!(
        file.as_file().metadata()?.len() <= 4096,
        "Invalid download ID."
    );
    file.persist_noclobber(&path)?;
    let reply = path.with_extension("reply");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match fs::read(&reply) {
            Ok(data) => {
                let _ = fs::remove_file(reply);
                return serde_json::from_slice::<Reply>(&data)?.map_err(anyhow::Error::msg);
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        if Instant::now() >= deadline {
            let _ = fs::remove_file(path);
            bail!("The active queue did not respond. Check its status before retrying.");
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

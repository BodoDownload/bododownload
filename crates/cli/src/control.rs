//! The engine already grants exactly one process the queue lock. Route
//! control commands to that process via atomic files in the private state
//! directory. There is no listener, background service or second writer.
//! Every run has a fresh ID so a crashed command cannot replay on restart.
use crate::{args::Request, output::Row};
use anyhow::{bail, Context, Result};
use bododownload_engine::{Download, Engine};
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
            Self::Pause { id } => engine.pause(id)?,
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

    pub fn service(&self, mut apply: impl FnMut(Request) -> Result<Vec<Row>>) -> Result<()> {
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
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
            let mut temp = NamedTempFile::new_in(&self.directory)?;
            serde_json::to_writer(&mut temp, &reply)?;
            // A client that exited or left a stale reply must not interrupt a transfer.
            if let Err(error) = temp.persist_noclobber(path.with_extension("reply")) {
                if error.error.kind() != ErrorKind::AlreadyExists {
                    return Err(error.into());
                }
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

//! A stable view for scripts and the terminal. Never print request URLs,
//! redirect chains, private stage paths or HTTP credentials.
use anyhow::Result;
use bododownload_engine::{Download, DownloadState};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub id: String,
    file_name: String,
    path: PathBuf,
    pub state: DownloadState,
    bytes_written: u64,
    total_bytes: Option<u64>,
    speed_bps: u64,
    error: Option<String>,
}

impl From<Download> for Row {
    fn from(d: Download) -> Self {
        Self {
            path: PathBuf::from(&d.directory).join(&d.file_name),
            id: d.id,
            file_name: d.file_name,
            state: d.state,
            bytes_written: d.bytes_written,
            total_bytes: d.total_bytes,
            speed_bps: d.speed_bps,
            error: d.error,
        }
    }
}

fn safe(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '�' } else { c })
        .collect()
}

pub fn report(rows: &[Row], json: bool, quiet: bool) -> Result<()> {
    let mut out = io::stdout().lock();
    if json {
        serde_json::to_writer(&mut out, rows)?;
        writeln!(out)?;
    } else {
        for row in rows {
            if !quiet {
                let size = row.total_bytes.map(|n| format!("/{n}")).unwrap_or_default();
                writeln!(
                    out,
                    "{}  {:?}  {}{} B  {}",
                    row.id,
                    row.state,
                    row.bytes_written,
                    size,
                    safe(&row.path.to_string_lossy())
                )?;
            }
            if let Some(message) = &row.error {
                writeln!(
                    io::stderr().lock(),
                    "{}: {}",
                    safe(&row.file_name),
                    safe(message)
                )?;
            }
        }
    }
    Ok(())
}

pub struct Progress {
    last: Option<Instant>,
    enabled: bool,
}

impl Progress {
    pub fn new(silent: bool) -> Self {
        Self {
            last: None,
            enabled: !silent && io::stderr().is_terminal(),
        }
    }

    pub fn tick(&mut self, engine: &bododownload_engine::Engine) {
        if !self.enabled
            || self
                .last
                .is_some_and(|t| t.elapsed() < Duration::from_millis(250))
        {
            return;
        }
        let active = engine.active_transfers();
        let Some(first) = active.first() else { return };
        let bytes: u64 = active.iter().map(|f| f.speed_bps).sum();
        let more = match active.len() {
            1 => String::new(),
            n => format!(" +{} more", n - 1),
        };
        let name: String = first.file_name.chars().take(28).collect();
        let percent = match first.total_bytes {
            Some(total) if total > 0 => {
                format!("{:3.0}%", first.bytes_written as f64 * 100.0 / total as f64)
            }
            _ => format!("{} B", first.bytes_written),
        };
        let _ = write!(
            io::stderr().lock(),
            "\r{:<76}",
            format!(
                "{} {}{}  {:.1} MiB/s",
                safe(&name),
                percent,
                more,
                bytes as f64 / 1048576.
            )
        );
        self.last = Some(Instant::now());
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        if self.last.is_some() {
            let _ = writeln!(io::stderr().lock());
        }
    }
}

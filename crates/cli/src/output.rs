//! A stable view for scripts and the terminal. Never print request URLs,
//! redirect chains, private stage paths or HTTP credentials.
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
        let mut path = PathBuf::from(plain(&d.directory).as_ref()).join(&d.file_name);
        if cfg!(windows) && path.as_os_str().len() >= 260 {
            // Only the extended form can open a path this long.
            path = PathBuf::from(&d.directory).join(&d.file_name);
        }
        Self {
            path,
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

/// Windows programs reject the extended form that canonical folders have there.
fn plain(directory: &str) -> std::borrow::Cow<'_, str> {
    if !cfg!(windows) {
        return directory.into();
    }
    match directory.strip_prefix(r"\\?\") {
        Some(rest) if rest.starts_with(r"UNC\") => format!(r"\\{}", &rest[4..]).into(),
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.into(),
        _ => directory.into(),
    }
}

/// Terminal columns, counting the scripts and symbols that take two.
fn columns(c: char) -> usize {
    1 + usize::from(c >= '\u{1100}')
}

/// One line that is always the same width, so that it covers the previous one.
fn progress_line(name: &str, rest: &str) -> String {
    let mut used = 0;
    let mut line: String = safe(name)
        .chars()
        .take_while(|&c| {
            used += columns(c);
            used <= 28
        })
        .collect();
    line.push(' ');
    line.push_str(rest);
    let width: usize = line.chars().map(columns).sum();
    line.extend(std::iter::repeat_n(' ', 76_usize.saturating_sub(width)));
    line
}

fn safe(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '�' } else { c })
        .collect()
}

pub fn report(rows: &[Row], json: bool, quiet: bool) -> io::Result<()> {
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
        let percent = match first.total_bytes {
            Some(total) if total > 0 => {
                format!("{:3.0}%", first.bytes_written as f64 * 100.0 / total as f64)
            }
            _ => format!("{} B", first.bytes_written),
        };
        let _ = write!(
            io::stderr().lock(),
            "\r{}",
            progress_line(
                &first.file_name,
                &format!("{percent}{more}  {:.1} MiB/s", bytes as f64 / 1048576.)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_keeps_one_width_for_every_script() {
        for name in ["a.zip", &"long".repeat(20), &"動画".repeat(20), "a\nb"] {
            let line = progress_line(name, "42%  1.0 MiB/s");
            assert_eq!(line.chars().map(columns).sum::<usize>(), 76, "{line:?}");
            assert!(line.contains("42%") && !line.contains('\n'));
        }
    }
}

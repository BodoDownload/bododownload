use std::env;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bododownload_engine::{AddRequest, Download, DownloadState, Engine};
use serde_json::json;
use tokio::time::{sleep, timeout_at, Instant};

type ProbeResult<T> = Result<T, Box<dyn Error>>;

#[tokio::main]
async fn main() -> ProbeResult<()> {
    let arguments: Vec<_> = env::args().skip(1).collect();
    let [url, state_directory, output_directory, streams, timeout @ ..] = arguments.as_slice()
    else {
        return Err(
            "usage: transfer_probe URL STATE_DIR OUTPUT_DIR STREAMS [TIMEOUT_SECONDS]".into(),
        );
    };
    let timeout_seconds: u64 = match timeout {
        [] => 60,
        [seconds] => seconds.parse()?,
        _ => return Err("expected at most one timeout argument".into()),
    };
    let streams: usize = streams.parse()?;
    if streams == 0 || timeout_seconds == 0 {
        return Err("streams and timeout must be positive".into());
    }
    let state_directory = PathBuf::from(state_directory);
    prepare_directories(&state_directory, Path::new(output_directory))?;
    let engine = Engine::open(state_directory)?;
    let start = Instant::now();
    let deadline = start
        .checked_add(Duration::from_secs(timeout_seconds))
        .ok_or("the timeout is too large")?;
    let task = timeout_at(
        deadline,
        engine.add(AddRequest {
            url: url.clone(),
            directory: output_directory.clone(),
            file_name: Some("payload.bin".into()),
            connections: Some(streams),
        }),
    )
    .await??;
    let completed = match timeout_at(deadline, wait_for_completion(&engine, &task.id)).await {
        Ok(result) => result?,
        Err(error) => {
            let _ = engine.cancel(&task.id);
            return Err(error.into());
        }
    };
    let elapsed = start.elapsed().as_secs_f64();
    let file = PathBuf::from(&completed.directory).join(&completed.file_name);
    let size = file.metadata()?.len();
    if size != completed.bytes_written || completed.total_bytes.is_some_and(|total| total != size) {
        return Err("the published file length disagreed with the completed transfer".into());
    }
    println!(
        "{}",
        json!({
            "state": completed.state,
            "requested_streams": streams,
            "bytes": size,
            "elapsed_seconds": elapsed,
            "bytes_per_second": size as f64 / elapsed,
            "file": file,
        })
    );
    Ok(())
}

fn prepare_directories(state_directory: &Path, output_directory: &Path) -> ProbeResult<()> {
    std::fs::create_dir_all(state_directory)?;
    if state_directory.read_dir()?.next().transpose()?.is_some() {
        return Err("the probe requires an empty state directory".into());
    }
    std::fs::create_dir_all(output_directory)?;
    Ok(())
}

async fn wait_for_completion(engine: &Engine, id: &str) -> ProbeResult<Download> {
    loop {
        let task = engine
            .list()
            .into_iter()
            .find(|task| task.id == id)
            .ok_or("the transfer disappeared from the queue")?;
        match task.state {
            DownloadState::Completed => return Ok(task),
            DownloadState::Failed | DownloadState::Canceled | DownloadState::Paused => {
                return Err(format!(
                    "transfer stopped in {:?}: {}",
                    task.state,
                    task.error.as_deref().unwrap_or("no error detail"),
                )
                .into());
            }
            _ => sleep(Duration::from_millis(25)).await,
        }
    }
}

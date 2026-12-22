mod args;
mod control;
mod destination;
mod output;

use anyhow::{Context, Result};
use args::{Cli, Command, Limits, Request};
use bododownload_engine::{DownloadState, Engine, Error};
use control::Owner;
use destination::Destination;
use output::{Progress, Row};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

fn state_directory(directory: Option<PathBuf>) -> Result<PathBuf> {
    let root = directory
        .or_else(|| dirs::data_local_dir().map(|p| p.join("bododownload-cli")))
        .context("Specify a CLI queue with --state-dir.")?;
    anyhow::ensure!(
        !root.as_os_str().is_empty(),
        "Specify a non-empty state directory."
    );
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .recursive(true)
        .create(&root)
        .context("Cannot create the CLI state directory.")?;
    let root = root.canonicalize()?;
    for name in ["queue", "control"] {
        let path = root.join(name);
        builder.create(&path)?;
        anyhow::ensure!(
            path.canonicalize()? == path,
            "Use a local directory for CLI state."
        );
    }
    Ok(root)
}

fn configure(engine: &Engine, limits: Limits) -> Result<()> {
    if let Some(n) = limits.parallel {
        engine.set_max_active(n)?;
    }
    if let Some(n) = limits.speed_limit {
        engine.set_speed_limit((n != 0).then_some(n))?;
    }
    Ok(())
}

fn snapshots(engine: &Engine, ids: &[String]) -> Result<Vec<Row>> {
    ids.iter()
        .map(|id| Ok(engine.download(id)?.into()))
        .collect()
}

// One foreground process owns the store. A simultaneous CLI command uses
// that owner's snapshots and transitions, never a stale view of the queue.
async fn transfer(
    root: &Path,
    engine: &Engine,
    mut ids: Vec<String>,
    silent: bool,
) -> Result<(Vec<Row>, u8)> {
    if ids.is_empty() {
        return Ok((vec![], 0));
    }
    let owner = Owner::listen(root)?;
    let mut progress = Progress::new(silent);
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    let mut interrupted = false;
    engine.set_dispatch_scope(Some(&ids));
    engine.resume_dispatch();
    while engine.has_transfer_work() || engine.has_running_transfers() {
        tokio::select! {
            result = &mut interrupt => {
                result?;
                if interrupted {
                    // Stopping can wait on a system call that never returns.
                    std::process::exit(130);
                }
                interrupt.set(tokio::signal::ctrl_c());
                interrupted = true;
                engine.suspend_dispatch();
                engine.pause_active()?;
            }
            _ = tick.tick() => {
                progress.tick(engine);
                owner.service(|request| {
                    anyhow::ensure!(
                        !interrupted || matches!(request, Request::List | Request::Status { .. }),
                        "The active queue is stopping. Try again in a moment."
                    );
                    let rows = request.apply(engine)?;
                    if let Request::Resume { id } = request {
                        if !ids.contains(&id) {
                            ids.push(id);
                            engine.set_dispatch_scope(Some(&ids));
                        }
                    }
                    Ok(rows)
                });
            }
        }
    }
    let rows = snapshots(engine, &ids)?;
    let code = if interrupted {
        130
    } else {
        u8::from(rows.iter().any(|row| row.state != DownloadState::Completed))
    };
    Ok((rows, code))
}

async fn execute(root: &Path, command: Command, silent: bool) -> Result<(Vec<Row>, u8)> {
    let state = root.join("queue");
    let engine;
    let ids = match command {
        Command::Download(input) => {
            let destination = Destination::new(&input, root)?;
            engine = control::open(root, || {
                if input.organize {
                    Engine::open_organized(state.clone(), &destination.directory, false, None)
                } else {
                    Engine::open(state.clone())
                }
            })
            .await?
            .ok_or(Error::QueueInUse)?;
            engine.suspend_dispatch();
            let ids = destination.enqueue(&engine, &input).await?;
            configure(&engine, input.limits)?;
            if input.queue_only {
                return Ok((snapshots(&engine, &ids)?, 0));
            }
            ids
        }
        Command::Run(limits) => {
            engine = control::open(root, || Engine::open(state.clone()))
                .await?
                .ok_or(Error::QueueInUse)?;
            engine.suspend_dispatch();
            configure(&engine, limits)?;
            engine
                .list()
                .into_iter()
                .filter(|d| d.state == DownloadState::Queued)
                .map(|d| d.id)
                .collect()
        }
        Command::Control(request) => {
            engine = match control::open(root, || Engine::open(state.clone())).await? {
                Some(engine) => engine,
                None => return Ok((control::send(root, request).await?, 0)),
            };
            engine.suspend_dispatch();
            let rows = request.apply(&engine)?;
            let Request::Resume { id } = request else {
                return Ok((rows, 0));
            };
            vec![id]
        }
    };
    transfer(root, &engine, ids, silent).await
}

async fn run(cli: Cli) -> Result<ExitCode> {
    let root = state_directory(cli.state_dir)?;
    let quiet = cli.quiet
        && !matches!(
            cli.command,
            Command::Control(Request::List | Request::Status { .. })
        );
    let (rows, code) = execute(&root, cli.command, quiet || cli.json).await?;
    match output::report(&rows, cli.json, quiet) {
        // The reader, such as `head`, has everything it wanted.
        Err(error) if error.kind() == ErrorKind::BrokenPipe => {}
        result => result?,
    }
    Ok(ExitCode::from(code))
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(anyhow::Error::from)
        .and_then(|runtime| {
            let result = runtime.block_on(run(cli));
            // Transfers have stopped. Do not wait for a name lookup that hangs.
            runtime.shutdown_background();
            result
        });
    result.unwrap_or_else(|error| {
        let _ = writeln!(std::io::stderr(), "bododownload-cli: {error:#}");
        ExitCode::FAILURE
    })
}

//! Parse a whole invocation before opening the queue or admitting any links.
use bododownload_engine::{suggested_filename, MAX_ACTIVE, MAX_CONNECTIONS};
use clap::{error::ErrorKind, Args, CommandFactory, Parser, Subcommand};
use std::{ffi::OsString, path::PathBuf};

#[derive(Debug, Parser)]
#[command(
    name = "bododownload-cli",
    version = option_env!("BODO_CLI_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")),
    about = "Download files and manage the BodoDownload command-line queue",
    after_help = "Examples
  bododownload-cli https://example.org/archive.zip
  bododownload-cli download --organize -d downloads https://example.org/video.mp4
  bododownload-cli list --json
  bododownload-cli resume <ID>"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,

    /// Write results as JSON
    #[arg(long, global = true)]
    pub json: bool,

    /// Suppress progress and routine messages. JSON results and errors still appear
    #[arg(short, long, global = true)]
    pub quiet: bool,

    /// Store the CLI queue and checkpoints in this folder
    #[arg(
        long,
        global = true,
        value_name = "DIR",
        env = "BODODOWNLOAD_CLI_STATE_DIR",
        hide_env_values = true
    )]
    pub state_dir: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Download one or more HTTP or HTTPS links
    Download(Download),
    /// Process saved queued downloads until the queue is empty
    Run(Limits),
    #[command(flatten)]
    Control(Request),
}

#[derive(Debug, Subcommand, serde::Serialize, serde::Deserialize)]
pub enum Request {
    /// List downloads in the CLI queue and their IDs
    List,
    /// Show details for one download
    Status { id: String },
    /// Pause a queued or active download and keep its progress
    Pause { id: String },
    /// Resume a paused download or retry a failed one
    Resume { id: String },
    /// Cancel an unfinished download and discard its partial file
    Cancel { id: String },
}

#[derive(Debug, Args)]
pub struct Download {
    /// HTTP or HTTPS links. Quote URLs that contain shell characters such as &
    #[arg(required = true, value_name = "URL")]
    pub urls: Vec<String>,

    /// Save one download with this file name or path
    #[arg(short, long, value_name = "FILE", conflicts_with_all = ["directory", "organize"])]
    pub output: Option<PathBuf>,

    /// Save downloads in this folder (default is the current directory)
    #[arg(short, long, value_name = "DIR")]
    pub directory: Option<PathBuf>,

    /// Create subfolders by file type in the destination folder
    #[arg(long)]
    pub organize: bool,

    /// Limit connections per file
    #[arg(long, value_name = "N", value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..=MAX_CONNECTIONS as u64))]
    pub connections: Option<usize>,

    /// Check one file against its expected SHA-256 digest before saving
    #[arg(long, value_name = "HEX", value_parser = sha256)]
    pub sha256: Option<[u8; 32]>,

    /// Save the links for a later 'bododownload-cli run'
    #[arg(long)]
    pub queue_only: bool,

    #[command(flatten)]
    pub limits: Limits,
}

#[derive(Debug, Args)]
pub struct Limits {
    /// Set how many files the queue can download at once
    #[arg(long, value_name = "N", value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..=MAX_ACTIVE as u64))]
    pub parallel: Option<usize>,

    /// Set the shared queue speed limit. Use 0 to remove the limit
    #[arg(long, value_name = "BYTES_PER_SECOND")]
    pub speed_limit: Option<u64>,
}

fn sha256(value: &str) -> Result<[u8; 32], &'static str> {
    const INVALID: &str = "expected 64 hexadecimal digits";
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(INVALID);
    }
    let mut digest = [0; 32];
    for (i, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[2 * i..2 * i + 2], 16).map_err(|_| INVALID)?;
    }
    Ok(digest)
}

impl Cli {
    pub fn parse() -> Self {
        Self::try_parse_from(std::env::args_os()).unwrap_or_else(|error| error.exit())
    }

    fn try_parse_from(
        args: impl IntoIterator<Item = impl Into<OsString>>,
    ) -> Result<Self, clap::Error> {
        let mut args: Vec<OsString> = args.into_iter().map(Into::into).collect();
        let mut parsed = <Self as Parser>::try_parse_from(&args);
        // Let clap resolve explicit commands first. The shorthand uses the same
        // argument definitions and accepts options on either side of the URL.
        if parsed.as_ref().is_err_and(|error| {
            matches!(
                error.kind(),
                ErrorKind::InvalidSubcommand | ErrorKind::UnknownArgument
            )
        }) && args.iter().skip(1).any(|arg| {
            arg.to_str()
                .and_then(|text| text.split_once("://"))
                .is_some_and(|(scheme, _)| {
                    scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
                })
        }) {
            args.insert(1, "download".into());
            parsed = <Self as Parser>::try_parse_from(args);
        }
        let cli = parsed.map_err(|error| {
            // A misplaced argument (e.g. a URL instead of a number) can make
            // clap print an entire signed link in the diagnostic.
            if error.use_stderr() && error.to_string().contains("://") {
                Self::command().error(error.kind(), "Check the command and option values.")
            } else {
                error
            }
        })?;
        if let Command::Download(download) = &cli.command {
            if download.urls.len() > 1 && (download.output.is_some() || download.sha256.is_some()) {
                return Err(Self::command().error(
                    ErrorKind::ArgumentConflict,
                    "--output and --sha256 each require a single URL.",
                ));
            }
            if let Some(index) = download
                .urls
                .iter()
                .position(|url| suggested_filename(url).is_none())
            {
                return Err(Self::command().error(
                    ErrorKind::ValueValidation,
                    format!(
                        "URL {} must be HTTP or HTTPS without embedded credentials.",
                        index + 1
                    ),
                ));
            }
        }
        Ok(cli)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://example.org/manual.pdf";

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("bododownload-cli").chain(args.iter().copied()))
    }

    #[test]
    fn usage_is_consistent_and_help_is_successful() {
        Cli::command().debug_assert();
        for args in [&["--help"][..], &["download", "--help"], &["run", "--help"]] {
            assert_eq!(parse(args).unwrap_err().kind(), ErrorKind::DisplayHelp);
        }
        assert_eq!(
            parse(&["--version"]).unwrap_err().kind(),
            ErrorKind::DisplayVersion
        );
    }

    #[test]
    fn explicit_and_short_downloads_accept_options_before_and_after_links() {
        for command in [Some("download"), None] {
            let mut args = vec!["--json"];
            args.extend(command);
            args.extend([
                "-d",
                "my downloads",
                URL,
                "--organize",
                "http://example.org/b",
                "--quiet",
                "--connections",
                "8",
                "--parallel",
                "2",
                "--speed-limit",
                "1024",
                "--queue-only",
                "--state-dir",
                "my state",
            ]);
            let cli = parse(&args).unwrap();
            assert!(cli.json && cli.quiet);
            assert_eq!(cli.state_dir, Some(PathBuf::from("my state")));
            let Command::Download(download) = cli.command else {
                panic!()
            };
            assert_eq!(download.urls, [URL, "http://example.org/b"]);
            assert_eq!(download.directory, Some(PathBuf::from("my downloads")));
            assert!(download.organize && download.queue_only);
            assert_eq!(download.connections, Some(8));
            assert_eq!(download.limits.parallel, Some(2));
            assert_eq!(download.limits.speed_limit, Some(1024));
        }
    }

    #[test]
    fn output_and_checksum_apply_to_one_file() {
        let digest = "aB".repeat(32);
        let Command::Download(d) = parse(&[URL, "-o", "manual.pdf", "--sha256", &digest])
            .unwrap()
            .command
        else {
            panic!()
        };
        assert_eq!(d.sha256, Some([0xab; 32]));
        assert_eq!(d.output, Some(PathBuf::from("manual.pdf")));
        for args in [
            &["download", URL, URL, "-o", "single"][..],
            &["download", URL, URL, "--sha256", &digest],
            &["download", URL, "-o", "output", "-d", "dir"],
            &["download", URL, "-o", "output", "--organize"],
        ] {
            assert_eq!(parse(args).unwrap_err().kind(), ErrorKind::ArgumentConflict);
        }
        for invalid in [
            "aa".into(),
            "0".repeat(65),
            "abeg".repeat(16),
            "é".repeat(32),
        ] {
            assert!(parse(&["download", URL, "--sha256", &invalid]).is_err());
        }
    }

    #[test]
    fn limits_follow_engine_bounds_and_distinguish_zero_from_absent() {
        let Command::Run(run) = parse(&[
            "run",
            "--parallel",
            &MAX_ACTIVE.to_string(),
            "--speed-limit",
            "0",
        ])
        .unwrap()
        .command
        else {
            panic!()
        };
        assert_eq!(run.speed_limit, Some(0));
        let Command::Download(d) = parse(&[URL, "--connections", &MAX_CONNECTIONS.to_string()])
            .unwrap()
            .command
        else {
            panic!()
        };
        assert_eq!(d.limits.speed_limit, None);
        assert!(parse(&["run", "--parallel", "0"]).is_err());
        assert!(parse(&["run", "--parallel", &(MAX_ACTIVE + 1).to_string()]).is_err());
        assert!(parse(&[URL, "--connections", "0"]).is_err());
        assert!(parse(&[URL, "--connections", &(MAX_CONNECTIONS + 1).to_string()]).is_err());
    }

    #[test]
    fn invalid_urls_fail_before_admission_without_repeating_secrets() {
        let private = "https://secret@example.org/a?token=secret";
        for args in [
            &[private][..],
            &["download", URL, private],
            &["download", "file:///secret"],
            &["download", URL, "--connections", private],
        ] {
            let error = parse(args).unwrap_err().to_string();
            assert!(!error.contains("secret"), "{error}");
        }
        assert!(parse(&["download"]).is_err());
    }
}

# BodoDownload CLI

`bododownload-cli` downloads HTTP and HTTPS links from a terminal. It uses the same Rust transfer engine as the desktop app and keeps a separate queue. You can run it without a desktop session.

## Install

For a tester build, sign in to GitHub and open a successful [development build](https://github.com/BodoDownload/bododownload/actions/workflows/package.yml?query=branch%3Adevelopment+is%3Asuccess). Under **Tester downloads**, choose the CLI for your computer. Unzip the GitHub Actions download first, then extract the archive inside.

| Platform | CLI archive | Run from the extracted folder |
| --- | --- | --- |
| Windows x64 | `bododownload-cli-windows-x64.zip` | `.\bododownload-cli.exe --help` in PowerShell |
| Linux x64 | `bododownload-cli-linux-x64.tar.gz` | `./bododownload-cli --help` |
| Linux ARM64 | `bododownload-cli-linux-arm64.tar.gz` | `./bododownload-cli --help` |
| macOS on Apple silicon or Intel | `bododownload-cli-macos-universal.tar.gz` | `./bododownload-cli --help` |

Put the executable in a folder on your `PATH` to use the shorter commands below. To update, stop any running transfers with **Ctrl+C** and replace the executable. Your queue stays in the same [state directory](#scripts-and-separate-queues).

To build and install from a source checkout with Rust, run `cargo install --locked --path crates/cli` at the repository root.

## Download a file

```sh
bododownload-cli https://example.org/ -o example.html
bododownload-cli download --help
```

You can omit `download` when supplying a URL. Quote links containing shell characters such as `&`. A download runs in the foreground and saves in the current directory by default. It processes only the links you supply. Use `run` for previously queued files.

- **Choose a file** with `-o FILE` or `--output FILE`. An existing file at that path stops the download. With no explicit filename, the CLI derives a safe name from the URL and adds a number if needed.
- **Try again** by running the same command. It continues a paused or failed download of that link in that folder instead of adding another.
- **Choose a folder** with `-d DIR` or `--directory DIR`. Add `--organize` to sort by type, for example PDFs into `Documents` and ZIPs into `Compressed`. Use `-o` separately from these options.
- **Verify a file** with `--sha256 HEX`. Supply the publisher's 64 hexadecimal digits. The engine checks the digest before making the finished file available. Both `--sha256` and `-o` require a single URL.

## Queue several files

Replace the example links with your own. The first command records the files and exits. The last command starts the queued transfers.

```sh
bododownload-cli download --queue-only -d downloads --organize "https://example.org/manual.pdf" "https://example.org/archive.zip"
bododownload-cli list
bododownload-cli run --parallel 2 --speed-limit 5000000
```

| Option | Effect |
| --- | --- |
| `--parallel N` | Download 1–20 files at a time. |
| `--speed-limit N` | Share N bytes per second across all downloads. Use 0 to remove the limit. |
| `--connections N` | Allow 1–64 connections per new file. A server can allow fewer. |

`download` and `run` save the parallel and speed limits for that queue until you change them. `--connections` applies to the files you add with `download`.

## Control transfers

Use `bododownload-cli list` to find a download ID. Replace `ID` in the commands below. You can also run them from another terminal while a transfer is active.

| Command | Effect |
| --- | --- |
| `bododownload-cli status ID` | Show one download's current state and progress. |
| `bododownload-cli pause ID` | Pause a queued or active download and keep its progress. If the server cannot resume the file, the command stops with an error and the download continues. Add `--discard-progress` to pause it anyway and start over later. |
| `bododownload-cli resume ID` | Continue a paused file or retry a failed transfer. |
| `bododownload-cli cancel ID` | Cancel an unfinished download and discard its partial file. |

Press **Ctrl+C** to pause active transfers and exit with code 130. A file from a server that cannot resume starts over next time. Press it again to exit without waiting. Use `resume ID` for a paused download. `run` processes queued files and leaves paused files alone.

## Scripts and separate queues

Use `bododownload-cli list --json` or `bododownload-cli status ID --json` to read an array of results. Each entry has `id`, `fileName`, `path`, `state`, `bytesWritten`, `totalBytes`, `speedBps` and `error`. The CLI omits the source URL. `--quiet` suppresses progress and routine messages while preserving errors, JSON results and the output of `list` and `status`.

For foreground downloads, exit code 0 means every requested file finished. Exit code 1 indicates an error or an unfinished transfer. With `--queue-only`, exit code 0 means the queue accepted the links.

The default queue lives in `bododownload-cli` under your operating system's local application data folder. Set `--state-dir DIR` or `BODODOWNLOAD_CLI_STATE_DIR` to use another queue. The flag takes priority. Each state directory has one foreground transfer process. Use the same state directory from a second terminal to control it. Use `--directory` to change where the downloaded files go.

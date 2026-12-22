# BodoDownload

BodoDownload is a download manager from ByBodo Inc. The native apps share a Rust transfer engine and a [Slint interface](crates/slint-app/README.md) on macOS, Linux, Windows, Android and iOS.

## Linux desktop and command line

Choose a [tester build](docs/development.md) for your system. For the Linux desktop app on Debian or Ubuntu, run `dpkg --print-architecture`. Use the `linux-x64` DEB for `amd64` or the `linux-arm64` DEB for `arm64`.

The [standalone CLI](docs/cli.md) runs on Windows x64, Linux x64 and ARM64, and both Intel and Apple silicon Macs. It shares the Rust engine, keeps a separate queue and needs no desktop session. To try it from a source checkout with Rust installed, run the following commands.

```sh
cargo install --locked --path crates/cli
bododownload-cli https://example.org/ -o example.html
bododownload-cli list --json
```

## Run the desktop app locally

Install Rust, Node.js, pnpm, and the platform's [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/). From this checkout:

```sh
pnpm install --frozen-lockfile
pnpm tauri dev
```

Add an HTTP or HTTPS URL and choose a destination folder. Range-capable servers with a strong validator can serve multiple byte ranges in parallel. Other servers use one stream. Pause, resume, retry, and inspect transfers from the queue. A download appears under its final name only after all its bytes have been written and any required checksums match.

The app warns before a manual pause would discard received bytes. Canceling the warning leaves the download running. For large resumable files the engine tests whether more connections help and backs off when the server limits them. Your connection setting is the maximum.

To start the web UI with simulated downloads instead of the native engine:

```sh
pnpm run dev
```

## Downloading several files

Paste up to 100 HTTP or HTTPS links separated by spaces or newlines. **Review links** lets you choose which ones to add. Repeated URLs in one paste count once. Previously added items start unchecked. The queue ignores fragments when comparing addresses and keeps different query strings distinct. From a file's details, **Select files in this batch** selects the other visible members on that tab.

For one repeated link, open the existing file, resume the paused download or show its details. **Download again** creates a separate copy. The original stays in place.

## Where downloads go

BodoDownload sorts new files by extension. ZIP and split archives go to **Compressed**, PDFs to **Documents**, songs to **Music**, installers to **Programs**, movies to **Video** and pictures to **Images**. Other files go to **General**. The filters in **Ready** use the same categories.

On desktop the default is `Downloads/BodoDownload/<category>`. Choose a folder to save directly there. For a local download with a known size, the app checks free space before writing. To move a paused or failed download, open **Details → Change folder…**. The app copies saved ranges before switching folders. Resume or retry when ready. Old website and filename rules no longer affect new downloads.

The CLI saves to the current directory by default. Use `--directory DIR` to choose another folder and `--organize` to sort files by type.

## Automation

In **Settings → Automation**, choose **Download hours** for a local time window, Wi-Fi only or external power. Enter two 24-hour times for a custom window. An end time earlier than the start crosses midnight. All selected conditions must be met. An unknown power or Wi-Fi reading keeps a restricted download waiting. The app must be running to observe changes. See [iPhone background transfers](docs/ios.md) for system-managed downloads.

Interrupted network transfers retry automatically with increasing delays. Reconnecting can trigger an earlier retry. Manual pauses, expired links, storage errors and checksum failures need your attention. The queue shows the retry countdown and how many bytes have been verified. BodoDownload checks supported whole-file SHA-256 or SHA-512 digests from the server.

To check a file against a publisher’s SHA-256, open **Download options** in **New download** or the browser handoff and paste the 64 hexadecimal digits. This applies to a single download on this device. The expected checksum stays with the download across pauses and restarts.

To continue a partially downloaded file elsewhere, pause it, open its details and choose **Continue on…**. Both [paired devices](docs/lan.md) must be reachable on the local network. The sender keeps its paused copy.

## Browser download handoff

The [browser extension](https://bododownload.com/#browser-extension) works in Chrome, Edge, Brave,
Opera, Opera GX and Vivaldi. Open the desktop app and choose **Settings → Browser extension → Show folder**.
The app includes the unpacked **BodoDownload Extension** folder. Alternatively, extract
[BodoDownload-browser-extension.zip](https://github.com/BodoDownload/bododownload/releases/latest/download/BodoDownload-browser-extension.zip)
to a folder you’ll keep. On your browser’s extensions page, enable **Developer mode**, choose
**Load unpacked** and select the folder containing `manifest.json`. For development, select
`browser/chrome` instead. The release job runs `scripts/package-extension.sh` to create the ZIP.

**Catch downloads** is on by default. For eligible HTTP(S) downloads, BodoDownload opens **New download**.
Choose **Start download** to accept. Closing the prompt cancels the download. If the app cannot
take the download, the browser can try again. To leave ordinary downloads in your browser, turn off
**Catch downloads** in the extension. You can still right-click a link, video, audio player or image and
choose **Download with BodoDownload** when the browser provides a direct HTTP(S) file URL.
The extension uses Chrome’s download metadata to suggest filenames for media. It leaves playback,
streaming playlists and browser-only blob URLs alone.

On Android, long-press the file link in Chrome, choose **Share link**, and select **BodoDownload**.
Review the link in **New download** before starting it.

## Verify and package

```sh
cargo test -p bododownload-engine
cargo test --locked -p bododownload-cli
pnpm run check
pnpm run build
pnpm tauri build
```

Desktop packages can be built on their target OS. The Windows x64 NSIS installer can also be cross-built from macOS with cargo-xwin, LLVM/LLD, and NSIS. For Android, set up the [required SDKs and font compiler](crates/slint-app/README.md#production-builds), then run `bash crates/slint-app/mobile/android/package.sh debug`. Distribution uses `release X.Y.Z` with the [release signing key](docs/release.md#the-android-upload-key). Android uses a foreground service for active work and publishes completed files to `Download/BodoDownload`.

For isolated development, set `BODODOWNLOAD_DEV_DATA_DIR` to a separate directory before starting the debug app. The release build always uses the platform's app-local data folder.

## Continuous integration

[Development builds for testers](docs/development.md) run on pushes to `development`. The run summary lists the desktop packages and standalone CLI archives separately.

Pull requests run the [Verify](.github/workflows/verify.yml) and [Package](.github/workflows/package.yml)
workflows on GitHub-hosted Linux, macOS and Windows runners: they check the frontend and the Chrome
handoff, test the Rust workspace, and build desktop packages, CLI archives and an Android APK.
Every push to `main` queues a [signed release](docs/release.md). The workflow
increments the patch version and publishes only after the release checks and builds succeed.

## Design and performance

- [Product and engineering architecture](docs/architecture.md)
- [Interface design](docs/interface.md)

[Performance comparison](docs/performance.md) records the direct race against Mister Download Manager. The smaller loopback check compares one request with four overlapping ranges under a per-request cap.

```sh
cargo build --locked -p bododownload-engine --release --example transfer_probe
python3 scripts/bench-loopback.py target/release/examples/transfer_probe
```

## License

Source-available under the [PolyForm Noncommercial License 1.0.0](LICENSE.md): free to use, change
and share for any noncommercial purpose. Commercial use is reserved to ByBodo Inc. The BodoDownload
name and octopus mascot are not licensed for use by forks. See [CONTRIBUTING.md](CONTRIBUTING.md)
for how contributions are licensed.

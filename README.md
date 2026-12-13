# BodoDownload

BodoDownload is a download manager from ByBodo Inc. It uses a Rust transfer engine and a shared Svelte interface in Tauri, with dedicated desktop and Android layouts.

## Run locally

Install Rust, Node.js, pnpm, and the platform's [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/). From this checkout:

```sh
pnpm install --frozen-lockfile
pnpm tauri dev
```

Add an HTTP or HTTPS URL and choose a destination folder. Range-capable servers with a strong validator can serve multiple byte ranges in parallel. Other servers use one stream. Pause, resume, retry, and inspect transfers from the queue. A download appears under its final name only after all its bytes have been written.

To start the web UI with simulated downloads instead of the native engine:

```sh
pnpm run dev
```

## Browser download handoff

The browser extension in `browser/chrome` works in Chrome, Edge, Brave, Opera, Opera GX and Vivaldi. The desktop app registers itself with each installed browser every time it starts, so open it once first. Then open the browser's extensions page, turn on Developer mode, choose **Load unpacked** and pick `browser/chrome` (or unzip the release's `-browser-extension.zip`). Turn on **Catch downloads** in the extension, or right-click a link and choose **Download with BodoDownload**. `scripts/package-extension.sh` builds the zip.

Clicking an eligible HTTP(S) download opens the BodoDownload confirmation with the link and filename filled in. Chrome resumes if you close the confirmation or if BodoDownload cannot start the file. Links that require a signed-in browser session stay in Chrome if the direct request fails.

On Android, long-press the file link in Chrome, choose **Share link**, and select **BodoDownload**. The link opens in the existing Add Download screen for confirmation.

## Verify and package

```sh
cargo test -p bododownload-engine
pnpm run check
pnpm run build
pnpm tauri build
```

Desktop packages can be built on their target OS. The Windows x64 NSIS installer can also be cross-built from macOS with cargo-xwin, LLVM/LLD, and NSIS. For Android, set up the Android SDK, NDK, and Rust target, then run `pnpm tauri android build --target aarch64 --apk`. Distributing the APK requires a signature. Android uses a foreground service for active work. Completed files stay in app storage until exported with Save copy.

For isolated development, set `BODODOWNLOAD_DEV_DATA_DIR` to a separate directory before starting the debug app. The release build always uses the platform's app-local data folder.

## Continuous integration

Pull requests run the [Verify](.github/workflows/verify.yml) and [Package](.github/workflows/package.yml)
workflows on GitHub-hosted Linux, macOS and Windows runners: they check the frontend and the Chrome
handoff, test the Rust workspace, and build a test installer for every platform plus an Android APK.
Pushes to `main` run on the team's own Mac mini, which also launches the APK in an emulator.
Releases are described in [docs/release.md](docs/release.md).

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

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

For desktop Chrome, build BodoDownload and register its executable with `python3 scripts/register-browser-host.py /absolute/path/to/bododownload`. On macOS place the app in Applications and use the executable inside its `Contents/MacOS` directory. On Windows use the `.exe`. Then open `chrome://extensions`, enable Developer mode, and load `browser/chrome` as an unpacked extension. Open the extension menu and enable **Offer public downloads in BodoDownload**.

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

The [Verify workflow](.github/workflows/verify.yml) runs on pull requests to `main`, pushes to `main`, and manual dispatches. It installs the locked dependencies, checks the Svelte frontend and Chrome handoff, then builds the frontend and tests the Rust workspace on Linux, macOS, and Windows.

The [package workflow](.github/workflows/package.yml) builds a Windows x64 NSIS installer, Apple Silicon macOS DMG, Linux x64 DEB, and Android ARM64 debug APK. Run it manually or change package configuration in a pull request. The smoke builds verify package output on temporary runners. Release signing and downloads through R2 belong in a separate release workflow.

BodoDownload uses GitHub-hosted runners. For Montana onboarding, see [the shared CI setup](https://github.com/BodoVPN/ci#adding-an-org) for the GitHub App, restricted runner group, and host configuration steps.

## Design and performance

- [Product and engineering architecture](docs/architecture.md)
- [Interface design](docs/interface.md)

[Performance comparison](docs/performance.md) records the direct race against Mister Download Manager. The smaller loopback check compares one request with four overlapping ranges under a per-request cap.

```sh
cargo build --locked -p bododownload-engine --release --example transfer_probe
python3 scripts/bench-loopback.py target/release/examples/transfer_probe
```

# BodoDownload in Slint

The desktop packages, Android activity and iOS app use a shared Slint interface with the existing Rust engine. The phone layout starts below 840 logical pixels. The standalone workspace and lockfile support isolated previews, screenshots and mobile cross-compilation. The desktop host links the same crate through the root workspace. Svelte remains available for the browser preview and design comparisons.

## Run locally

Install Rust stable and the platform build tools. On Linux, install pkg-config and the development package for Fontconfig. X11 sessions also need libxkbcommon-x11-0. Use a current Node.js and pnpm from the project. From the repository root, prepare the existing design dependencies and an isolated Python environment.

```sh
pnpm install --frozen-lockfile
cd crates/slint-app
python3 -m venv target/fonts
target/fonts/bin/python -m pip install -r requirements.txt
export PYTHON="$PWD/target/fonts/bin/python"
cargo run --locked
```

On Windows use `py -m venv target/fonts` and `target\fonts\Scripts\python.exe`. In PowerShell set `$env:PYTHON = (Resolve-Path target\fonts\Scripts\python.exe).Path`.

The desktop preview stores its queue and preferences under `com.bododownload.client.slint` in the operating system's local data directory. New files go to `Downloads/BodoDownload/<type>` by default. Explicit destinations are preserved. Double-click a finished row to open its file. Set `BODODOWNLOAD_DEV_DATA_DIR` to a fresh directory to keep both state and downloads there. Avoid pointing this at a production queue.

The build generates Slint resources and Rust list metrics from the repository's [Flow design system](../../design/README.md#native-flow). From the repository root, run `pnpm gallery:slint` to inspect the controls with temporary settings. The gallery feature stays out of packaged builds.

## Standalone desktop previews

Use `python3 desktop/package.py` from this directory after the resource setup. It reports the path of the package in Cargo’s output directory. Add `--release` for an optimized local build or `--target` for a configured cross toolchain.

- macOS produces a locally signed `BodoDownload.app`. Closing the window keeps the menu bar active. Quit waits for active downloads to checkpoint and for new links and removals to be saved.
- Windows produces `BodoDownload.exe` with its icon embedded. Install the Windows SDK for MSVC or provide `windres` for MinGW. Set `WINDRES` to override the compiler path.
- Linux produces an ARM64 or x86-64 Debian package. Install `dpkg-deb` on the build host. Desktop folder selection uses the file picker and Reveal opens the parent directory.

The browser extension uses the same native messaging host identifier as the installed client. **Settings → Browser extension → Connect** redirects supported browsers to the current executable. Choose it only if you want that change. Starting the installed client normally registers it again. Browser offers have a separate 420 px Slint window, an expiry countdown, and the same acknowledgement and fallback logic as the shipping app. The development client skips automatic updates.

## Paired devices

Use **Settings → Devices → Pair a device** to paste a code, scan it with the phone camera, or show a rotating QR code. The receiver needs a private network address, a writable destination and TCP port 47631 available. Showing a code or choosing **Pair both ways** enables the receiver. Disable it in Settings to stop accepting jobs. Sending and receiving use the existing LAN client and host. Keep a mobile receiver open while pairing or receiving a request.

## Mobile development builds

The standalone builds below use `com.bododownload.client.slint`. Tester packages from `development` use `com.bododownload.client.dev` and compile the Rust UI with optimizations on Android and the iOS Simulator. Android still uses the shared debug signing key for in-place updates. Use the tester packages when measuring frame times.

Partial files stay private. Finished downloads appear under Downloads/BodoDownload on Android or in the local BodoDownload folder in Files on iOS and iPadOS. Tap a row to open a file. Use the folder button to see that folder in Ready. Existing private downloads remain accessible from the app.

### Android

On Linux or macOS set `JAVA_HOME`, `ANDROID_HOME` and `ANDROID_NDK_HOME` to the JDK, Android SDK and NDK directories. The script targets Android SDK 36 and uses build tools 36.0.0 by default. The development build was compiled with JDK 21 and NDK r30. The APK targets ARM64 devices on API 26 or later.

```sh
rustup target add aarch64-linux-android
mobile/android/build.sh
```

Android accepts a shared text link, runs active transfers in a foreground service and supports completion notifications. The camera is used only after you tap Scan and grant access. The script prints the verified APK path. Each invocation uses a disposable signing key. A new APK signed this way cannot update a previous installation in place. Use an emulator for development.

### iOS

Use Xcode on macOS. [Eligible HTTPS downloads](../../docs/ios.md) can continue in the background. Keep the app open for other transfers. Downloads are excluded from backups. The default target runs in an Apple silicon simulator. The second command builds an unsigned device bundle for subsequent signing and provisioning.

```sh
rustup target add aarch64-apple-ios-sim aarch64-apple-ios
mobile/ios/build.sh
mobile/ios/build.sh aarch64-apple-ios
```

## Reproduce a screen

From this directory, render the Svelte preview's sample queue with Slint's software renderer. Screens use fixed dimensions and the sample clock so they can be compared across revisions.

```sh
mkdir -p target
node examples/samples.mjs > target/samples.json
cargo run --locked --example screens -- target/samples.json target/phone.png phone
cargo test --locked --features production
cargo run --locked --example screens -- target/samples.json target/frames desktop-motion
cargo run --locked --example screens -- target/samples.json target/frames phone-motion
```

Use `desktop`, `phone`, `phone-narrow`, `phone-dark`, `ready`, `settings`, `add`, `menu`, `details`, `refresh`, `pair`, `select`, `pending`, `browser` or `browser-expanded`. For individual settings sheets, use `settings-count`, `settings-connections`, `settings-speed`, `settings-mode`, `settings-appearance` (theme picker), `settings-extension`, `settings-devices` or `settings-devices-peers`. Prefix a view with `phone-` to see its phone layout. Set `BODO_NATIVE_SNAPSHOT=1` to use the host window and renderer. The integration test uses two temporary queues, an isolated LAN host and a deterministic loopback HTTP response. It verifies file contents on both sides.

## What this port covers

The queue uses the project’s engine and scheduler. Quick Add shows pending rows, and New download can preview a link. Other actions include pause, resume, queue hold, reordering, speed and connection limits, range selection, delete with a 10 second Undo window, fresh links, details, and Ready search, filters and sorting. The desktop client uses the existing browser protocol, transfer events and peer registry. It does not require a running Tauri app.

The Slint components use the existing design tokens and shared assets for all 19 themes. They implement progress fills, stopped stripes, animated row moves, completion highlights, drawers, phone sheets, swipe actions, keyboard commands and toasts. Auto follows the platform color scheme. The app reads the OS reduced-motion preference at launch on Android, iOS, macOS and Windows.

## Production builds

Desktop builds use the repository’s Tauri bundler and the Slint entry point in `src-tauri/src/slint.rs`. Set up the font compiler above, return to the repository root and run `pnpm exec tauri build --ci --no-sign -- --locked` for an unsigned local package. Direct Windows and macOS builds support staging a signed update and applying it on restart. The installer initializes the updater plugin with no windows. Store editions use their store policy. Release signing and publication remain in the release and store workflows. Use the release dry run before distribution.

Android production packaging uses `mobile/android/package.sh debug` or `mobile/android/package.sh release X.Y.Z` with JDK 21, SDK 36 and NDK r30. The shell script links the ARM64 Slint activity, then Gradle assembles the APK (`universal`) and the Play bundle (`play`) using the existing signing configuration. Only the APK can [offer an APK update](../../docs/google-play.md#updates-only-through-play). The previous launcher name remains an alias. The release flavor uses API 24 as its minimum. The Apple project runs `mobile/ios/xcode.sh` to build its Rust archive. The store workflow continues to provision and sign the app through `scripts/apple-review-build.py`.

## Upgrading existing installations

Release builds read the original app identifier from the packaging configuration. Desktop uses the operating system’s local application data directory. iOS uses the app container’s Library/Application Support directory with the identifier appended. Android uses the private app data directory. The queue, transfer settings, checkpoints, folder bookmarks and LAN registry retain their formats. The engine rebases mobile download paths inside the current container.

On desktop, the first launch with `com.bododownload.client` also checks `com.bybodo.bododownload`. If the new location has no queue, the app locks both queues and moves missing state files and the LAN directory, with the queue moved last. An existing queue stays separate. No download files are moved. A downgrade to an older identifier requires restoring its state directory. Back up both directories before testing an upgrade with production data.

The importer reads WebKit preferences and an isolated snapshot of Chromium local storage. It also supports theme, appearance and connections from the Windows native queue settings. It creates missing `flow-preferences.json` and `lan/sent.json` files and records completion in `slint-import-v1.json`. Failed database reads leave the import retryable. Existing Slint files take precedence. The separate preview and Windows performance harness directories are outside the migration.

## Comparing motion

The two motion commands above capture the actual Settings transition every 40 ms through 320 ms using Slint’s simulated clock. The fixtures use the browser preview’s example devices on both viewport sizes. Native mobile builds omit desktop browser setup. Keep the same sample queue, appearance, font scale and viewport for comparisons. Rendering can vary with the platform’s text rasterizer and compositing backend.

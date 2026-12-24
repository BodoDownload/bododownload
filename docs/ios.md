# iPhone and iPad

The iOS and iPadOS apps use the shared Slint interface and Rust queue. New local HTTPS downloads can continue when you switch apps or lock the screen. Apple controls [background transfer timing](https://developer.apple.com/documentation/foundation/downloading-files-in-the-background). Swiping the app away cancels the system’s active tasks. Reopen the app to recover the queue.

## Background transfers

BodoDownload uses one background URLSession per app and one system stream per eligible file. The link preview marks system transfers as **Restarts if paused**. After bytes arrive, the app asks before a manual pause cancels the system request. Resuming that download starts a fresh request. Previously saved byte ranges, replacement links, links with characters that iOS would rewrite, incoming paired downloads, plain HTTP and downloads with a speed limit, schedule, charging or Wi-Fi restriction use the Rust HTTP worker. Keep the app open for those transfers. Changing these restrictions during a system transfer returns the file to the queue.

While the app is active, a transfer that stops making progress for 25 seconds enters the engine’s normal network recovery flow. A shorter loss of the network keeps the system request and what it has received. Switching away suspends this deadline. Returning to the app starts a fresh interval.

On launch the app reconnects to tasks by queue ID and original URL. It cancels unrelated tasks and honors a saved pause. If an interrupted delivery left a missing body or broken receipt, the app discards the incomplete delivery and requests the file again. The session moves completed bodies and response metadata into private storage before returning control to iOS. The engine checks the response, expected size and supported server checksums before publishing to Files.

## Storage and pairing

The queue and partial downloads live in the app’s private container. The app excludes downloads from device backups. On launch the queue binds records to the current container before recovering interrupted files. A known-size download checks free space before writing.

Finished files appear automatically in **Files → On My iPhone / iPad → BodoDownload**, organized by type. Tap a finished row to preview it or choose an app for unsupported formats. The folder button shows files from the same folder in Ready. Removing a row keeps the file unless you select **Also delete the files**. Older private downloads stay private and can still be opened.

Open **Settings → Devices → Pair a device** to start downloads on a paired phone, tablet or computer. You can also point the Camera app at the other device’s code. Turn on **Pair both ways** before scanning or entering the other device’s code to receive downloads too. You can also choose **Show my code** on iOS. Allow local network access and keep the app open while receiving. Camera access is only needed for scanning. See [paired-device downloads](lan.md).

## Building

Use macOS with Xcode and the iOS SDK, a matching simulator runtime, XcodeGen, CocoaPods, pnpm and Rust. Run these commands from the repository root on Apple silicon.

```sh
pnpm install --frozen-lockfile
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
mkdir -p src-tauri/gen/apple/{assets,Externals}
pnpm exec tauri ios dev
```

Select a simulator when prompted. The Xcode project is checked in. To change its structure, edit `src-tauri/gen/apple/project.yml` and run `xcodegen generate` in that folder. Keep the Slint build script, native delegates, app icons, permission descriptions and required-reason manifest when updating the project. For a standalone simulator package, run `bash crates/slint-app/mobile/ios/build.sh` after installing the [Slint build prerequisites](../crates/slint-app/README.md).

## Device archive

The App Store bundle uses `com.bododownload.client`. Increment `bundle.iOS.bundleVersion` in `src-tauri/tauri.ios.conf.json` for each upload of the same version and keep the Xcode project values in sync. Provide the repository's public `TAURI_UPDATER_PUBLIC_KEY` when building to enable signed minimum-version policies. The iOS app opens Apple's App Store for updates and only offers versions already visible on its iOS listing.

```sh
pnpm exec tauri ios build --target aarch64 --ci --no-sign --archive-only
```

The unsigned archive is under `src-tauri/gen/apple/build`. Export a distribution IPA with an Apple Distribution identity and an iOS App Store provisioning profile for the app. Keep profiles, signing identities and the App Store Connect key outside the repository. Verify the packaged manifest and validate the signed IPA before uploading.

## Transfer check

On macOS with APFS, use an isolated simulator and a throttled HTTPS loopback fixture with a certificate trusted only in that simulator. Serve the same file with valid and deliberately incorrect SHA-256 Content-Digest headers. Switch to Settings during transfer and check that only the valid file appears in `Documents/Documents`. Repeat with the simulator app process terminated mid-transfer. Verify that the system relaunches the app, the digest matches the original and the server receives just one GET per file. Install an update over the app. Tap the row in Ready and check that Quick Look opens the file. Confirm that removing the row leaves the file in Files by default.

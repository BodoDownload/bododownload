# iPhone and iPad

The iOS app uses the same Svelte controls and Rust transfer engine as desktop. Keep the app open during transfers. iOS can suspend the app when it leaves the foreground. If a transfer stops, reopen the queue and resume it. Progress recovery depends on the server supporting validated byte ranges. Background URLSession transfers are future work.

## Storage and pairing

The queue and downloads live in the app container. Downloads are excluded from device backups. On launch, the queue binds its records to the current container before recovering interrupted files. A known-size download checks the free space it needs before writing. Removing a download deletes the app's copy.

To keep a separate copy, choose a completed file under **Ready**, tap the save icon, then choose a location in Files. Cancel returns to the queue without deleting the original.

Open **Settings → Devices → Pair a device** to start downloads on a paired phone, tablet or computer. Turn on **Pair both ways** before scanning or entering the other device’s code to receive downloads too. You can also choose **Show my code** on iOS. Allow local network access and keep the app open while receiving. Camera access is only needed for scanning. See [paired-device downloads](lan.md).

## Building

Use macOS with Xcode and the iOS SDK, a matching simulator runtime, XcodeGen, CocoaPods, pnpm and Rust. Run these commands from the repository root on Apple silicon.

```sh
pnpm install --frozen-lockfile
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
mkdir -p src-tauri/gen/apple/{assets,Externals}
pnpm exec tauri ios dev
```

Select a simulator when prompted. The Xcode project is checked in. To change its structure, edit `src-tauri/gen/apple/project.yml` and run `xcodegen generate` in that folder. Keep the Swift Files bridge, registration in `main.mm`, app icons, permission descriptions and required-reason manifest when updating the project.

## Device archive

The App Store bundle uses `com.bybodo.bododownload`. Increment `bundle.iOS.bundleVersion` in `src-tauri/tauri.ios.conf.json` for each upload of the same version and keep the Xcode project values in sync. Provide the repository's public `TAURI_UPDATER_PUBLIC_KEY` when building to enable signed minimum-version policies. The iOS app opens Apple's App Store for updates and only offers versions already visible on its iOS listing.

```sh
pnpm exec tauri ios build --target aarch64 --ci --no-sign --archive-only
```

The unsigned archive is under `src-tauri/gen/apple/build`. Export a distribution IPA with an Apple Distribution identity and an iOS App Store provisioning profile for the app. Keep profiles, signing identities and the App Store Connect key outside the repository. Verify the packaged manifest and validate the signed IPA before uploading.

## Transfer check

On macOS with APFS, serve a small text file over HTTP on loopback. Enter its URL in the simulator's link field, submit, then compare the resulting app-private file against the fixture. Install an updated build over the app. Open **Ready**, export the file to **On My iPhone**, and compare the exported SHA-256 digest with the original. Repeat with Cancel and confirm the file remains available for another export. Verify camera pairing and Files providers on real hardware separately.

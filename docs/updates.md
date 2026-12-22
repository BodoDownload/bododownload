# App updates

Release builds check for an update at launch and every six hours. The transfer queue starts independently. A timeout, invalid response, or unavailable release leaves the current app usable. Browser previews and debug builds skip the check.

| Installation | When a newer release is available |
| --- | --- |
| Direct Windows x64 NSIS | Download the signed setup package in the background. Run it on the next launch. |
| Direct Apple silicon app | Download the signed app archive in the background. Replace the app on the next launch and reopen it. |
| Linux x64 and ARM64 | Offer the versioned Debian package for the installed architecture. The user opens the installer. |
| Sideloaded Android ARM64 | Offer the versioned APK. The user opens the installer. |
| Google Play | Open the Play listing. The bundle for Play is a separate Gradle flavor that cannot offer the APK, however it was installed. |
| [Mac App Store](mac-app-store.md) and [iOS](ios.md) | Check Apple's listing and open the App Store. This build excludes the desktop installer. |

Optional updates stay in **Settings → App**. Use **Check for updates** to check immediately. A writable direct desktop installation shows **Ready on launch** after verification. A normal launch installs the staged update before opening the queue. Checks continue in the meantime, and a newer release replaces the staged one. A launch handling a live browser download defers installation. If Windows setup finds the app still in use, it reopens the current version instead. A failed installer falls back to the manual package for that version. Store builds leave installation and any required confirmations to the store. See [Dev updates](development.md#automatic-dev-updates) for the separate tester channel.

The [standalone CLI](cli.md#install) uses a separate executable and queue. Update it manually by replacing the executable.

## Requiring an update

Every release signs the version in [`store/minimum-version`](release.md#update-policy). Use `0.0.0` for optional updates. For example, publishing `1.4.0` with a minimum of `1.2.0` lets people on `1.2.0` or newer defer. Older versions show a required prompt without a Later button. Escape, Android Back and clicking outside cannot dismiss it. This is an in-app policy after a successful check. An offline launch continues to work. The prompt closes when a later check no longer requires an update. A failed check leaves it open.

Only raise the minimum after the update is available to affected users. In particular, finish the Google Play rollout first. Apple store builds check the store listing for the device's region and require a version only when Apple lists a release meeting the signed minimum. Direct builds ignore releases that omit their platform.

## Release contract

The client reads [latest.json](https://github.com/BodoDownload/bododownload/releases/latest/download/latest.json) and its detached `latest.json.sig`. The release script signs the exact JSON bytes, including whitespace. It pins each installer to the corresponding stable tag in this repository. Do not edit the uploaded JSON by hand.

* The feed carries `version`, `minimumVersion`, and a `platforms` map keyed by OS and architecture. Each entry has a URL and a Tauri signature. The signature field is empty for manual packages.
* Build each release with the same `TAURI_UPDATER_PUBLIC_KEY` as the signing job. Keep its matching private key outside the app. Changing the public key without a transition release prevents existing installations from accepting new releases.
* A client built without a key can offer a manual installer from this repository. It cannot enforce a minimum or install a package automatically. With a key, a bad feed signature invalidates the check.
* Direct desktop clients verify the package and its signed version before staging and again before installing, using [Tauri's updater](https://v2.tauri.app/plugin/updater/). A cache entry contains the original signed feed and package, written with an atomic rename. Installation consumes the entry once. The automatic package limit is 128 MiB. On Windows, setup runs from the same cache folder, and a later launch removes it.
* Other store distributions can set `BODODOWNLOAD_STORE_URL` to their HTTPS listing at compile time. Disable the default desktop updater feature when building a store package.

Update checks send no download list, URLs, or file contents. They make ordinary HTTPS requests to GitHub Releases and, for Apple store builds, Apple's software lookup service.

Run `cargo test --locked -p bododownload updates::` for release policy, signature and cache tests. On macOS also run `cargo test --locked -p bododownload --no-default-features --features mac-app-store updates::` for store version and rollout checks.

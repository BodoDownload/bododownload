# Tester builds

Pushes to `development` run [Package](https://github.com/BodoDownload/bododownload/actions/workflows/package.yml?query=branch%3Adevelopment+is%3Asuccess) on GitHub-hosted runners. Choose a successful run, check the commit, then use **Tester downloads** in its summary. Sign in to GitHub to download. Links expire after seven days. The SHA-256 checksums cover the downloaded ZIP files. Ignore individual artifacts from incomplete or failed runs.

* On Windows x64, run the unsigned NSIS installer in a test account.
* On Apple Silicon Macs, open the unsigned DMG in a test environment. The app is not notarized.
* On Debian or Ubuntu, check `dpkg --print-architecture`. For `amd64` choose `linux-x64`. For `arm64` choose `linux-arm64`. Extract the ZIP, install the DEB in a test environment and launch `bododownload-dev`.
* On ARM64 Android, sideload the debug APK. Upgrading between test builds requires the same test key.
* For iOS, extract the inner ZIP on an Apple Silicon Mac. With an iPhone simulator booted, run `xcrun simctl install booted BodoDownload.app` and `xcrun simctl launch booted com.bododownload.client.dev`. This build cannot be installed on a physical iPhone.
* For Chromium browsers, extract the extension and choose **Load unpacked** in a separate test profile. Manually registering the browser integration changes the current OS user's native messaging host. Use a separate OS account for that test.

## Command line

Choose the [CLI archive](cli.md#install) for Windows x64, Linux x64, Linux ARM64 or macOS Universal. Extract the GitHub ZIP, then unpack the archive inside. Run `bododownload-cli --version` to check the build number (`0.1.<run>-dev`). The CLI has its own queue. To update, stop the CLI and replace its executable with the new build.

## Automatic Dev updates

Upgrade once to a build with background updating. Older versions still follow their original update prompts. Open **Settings → App → Check for updates** to check manually. Dev checks on launch and every 30 minutes until an update is staged. A failed check or download retries after 10 minutes. Checks and downloads run without a pop-up.

* On Windows and macOS, **Settings → App** shows **Update downloaded** once the package is verified. Select **Restart now** to save download progress, install and reopen the app. A normal **Quit** installs silently and leaves the app closed. Closing to the tray keeps it running. If the old build opens after an install attempt, **Update failed → Try again** checks for a verified package immediately. Otherwise the check retries after 10 minutes.
* On macOS, install in a writable Applications or ~/Applications folder. From a mounted DMG or a custom location, **View build** opens the manual download page.
* Linux downloads the DEB matching your CPU architecture. Select **Install update** when idle to open your desktop package installer.
* Android checks the Dev package ID, build number and signing certificate. An idle, backgrounded app can ask Android to complete the upgrade when installation from this source is already allowed. If Android needs consent, use **Install update** in Settings. Background checks never launch the permission screen.
* The [iOS Simulator helper](ios-simulator-updates.md) runs on the Mac. Use `python3 scripts/update-ios-simulator.py --watch` for automatic updates of idle simulator installs. **View build** in Simulator opens the verified run. Physical iPhones have no Dev package in this workflow.
* The separately packaged unpacked Chromium extension checks in its popup. Download the new folder and reload the extension in the browser. Bundled extension files are replaced with their desktop app.

The Package workflow run number identifies the build. Only successful development pushes qualify. The final tester job signs a manifest of GitHub ZIP identities and hashes, including the CLI downloads, with the independent Ed25519 key in `DEV_UPDATE_SIGNING_KEY`. The app verifies the exact manifest bytes against `crates/slint-app/src/updates/dev-public.der`, checks the repository, branch, commit, run, platform, ID, expiry, size and digest against GitHub, then checks the downloaded ZIP before extraction. Keep this signing key separate from the stable feed and OS signing identities. A key change requires a transition build or manual installation.

Public ZIP retrieval uses nightly.link over HTTPS without credentials. If the mirror is unavailable, background checks retry. The signed-in GitHub links above remain available until expiry. An expired artifact requires another successful build.

The app uses the identifier `com.bododownload.client.dev` and an independent queue. Desktop builds skip automatic browser registration and stable updates. Use disposable files and destinations. The Downloads folder is still shared. Test production upgrades using fixtures in isolated environments.

A development push does not publish a GitHub release or update the website, updater feed, or stores. Do not merge to `main` until approved for production. Every push there triggers the signed release workflow.

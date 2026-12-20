# Tester builds

Pushes to `development` run [Package](https://github.com/BodoDownload/bododownload/actions/workflows/package.yml?query=branch%3Adevelopment+is%3Asuccess) on GitHub-hosted runners. Choose a successful run, check the commit, then use **Tester downloads** in its summary. Sign in to GitHub to download. Links expire after seven days. The SHA-256 checksums cover the downloaded ZIP files. Ignore individual artifacts from incomplete or failed runs.

* On Windows x64, run the unsigned NSIS installer in a test account.
* On Apple Silicon Macs, open the unsigned DMG in a test environment. The app is not notarized.
* On ARM64 Linux, install the DEB in a test environment.
* On ARM64 Android, sideload the debug APK. Upgrading between test builds requires the same test key.
* For iOS, extract the inner ZIP on an Apple Silicon Mac. With an iPhone simulator booted, run `xcrun simctl install booted BodoDownload.app` and `xcrun simctl launch booted com.bododownload.client.dev`. This build cannot be installed on a physical iPhone.
* For Chromium browsers, extract the extension and choose **Load unpacked** in a separate test profile. Manually registering the browser integration changes the current OS user's native messaging host. Use a separate OS account for that test.

## Automatic Dev updates

Install one build with the Dev updater manually. Earlier installers have no Dev channel and cannot discover the first upgrade. Windows, macOS, Linux and Android look for a newer successful `development` push on startup and every 30 minutes while running. A failed check retries after 10 minutes. Choose **Update now** to download, verify and launch the installer. Pause or finish active transfers first. **Later** defers the same offer until the next launch.

* Windows updates the existing Dev installation and reopens it. On a Mac, put BodoDownload Dev in Applications. The updater replaces a writable Dev bundle there or opens the DMG for installation in Finder.
* Linux hands the DEB to your desktop package installer. Android may ask for permission to install from BodoDownload Dev and requires system confirmation. Android only accepts an upgrade with the Dev package ID and the same signing certificate.
* The [iOS Simulator helper](ios-simulator-updates.md) runs on the Mac. Use `python3 scripts/update-ios-simulator.py --watch` for automatic updates of idle simulator installs. **View build** in Simulator opens the verified run. Physical iPhones have no Dev package in this workflow.
* The separately packaged unpacked Chromium extension checks in its popup. Download the new folder and reload the extension in the browser. Bundled extension files are replaced with their desktop app.

The Package workflow run number identifies the build. Release versions and store review status never select a Dev update. The apps read metadata directly from GitHub’s public API, restrict it to successful pushes in this repository, and check the run, commit, target, expiry, size and SHA-256. The ZIP comes through nightly.link without credentials. Its bytes must match GitHub’s digest before extraction. If access fails, use the signed-in tester links above. Expired artifacts need a newer successful build.

The app uses the identifier `com.bododownload.client.dev` and an independent queue. Desktop builds skip automatic browser registration and stable updates. Use disposable files and destinations. The Downloads folder is still shared. Test production upgrades using fixtures in isolated environments.

A development push does not publish a GitHub release or update the website, updater feed, or stores. Do not merge to `main` until approved for production. Every push there triggers the signed release workflow.

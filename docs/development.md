# Tester builds

Pushes to `development` run [Package](https://github.com/BodoDownload/bododownload/actions/workflows/package.yml?query=branch%3Adevelopment+is%3Asuccess) on GitHub-hosted runners. Choose a successful run, check the commit, then use **Tester downloads** in its summary. Sign in to GitHub to download. Links expire after seven days. The SHA-256 checksums cover the downloaded ZIP files. Ignore individual artifacts from incomplete or failed runs.

* On Windows x64, run the unsigned NSIS installer in a test account.
* On Apple Silicon Macs, open the unsigned DMG in a test environment. The app is not notarized.
* On ARM64 Linux, install the DEB in a test environment.
* On ARM64 Android, sideload the debug APK. Upgrading between test builds requires the same test key.
* For iOS, extract the inner ZIP on an Apple Silicon Mac. With an iPhone simulator booted, run `xcrun simctl install booted BodoDownload.app` and `xcrun simctl launch booted com.bododownload.client.dev`. This build cannot be installed on a physical iPhone.
* For Chromium browsers, extract the extension and choose **Load unpacked** in a separate test profile. Manually registering the browser integration changes the current OS user's native messaging host. Use a separate OS account for that test.

The app uses the identifier `com.bododownload.client.dev` and an independent queue. Desktop builds skip automatic browser registration and stable updates. Use disposable files and destinations. The Downloads folder is still shared. Test production upgrades using fixtures in isolated environments.

A development push does not publish a GitHub release or update the website, updater feed, or stores. Do not merge to `main` until approved for production. Every push there triggers the signed release workflow.

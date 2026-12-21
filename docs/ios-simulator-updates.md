# Updating BodoDownload Dev in Simulator

Use an Apple Silicon Mac with Xcode and Python 3.9 or newer. [Install Dev once](development.md) and leave the iOS simulator booted. The **View build** action in the simulator opens GitHub in Safari. The optional Mac helper installs the update.

1. Finish or pause downloads. Close Dev in the app switcher.
2. From the repository root, run `python3 scripts/update-ios-simulator.py`.
3. Reopen Dev on the simulator. Your queue and downloaded files stay in place.

For automatic checks every 15 minutes, run `python3 scripts/update-ios-simulator.py --watch` and leave that terminal open. Stop with Control-C. By default the helper checks every booted iOS simulator with Dev installed. Add `--udid <UUID>` to limit it to one. Find the UUID with `xcrun simctl list devices booted`.

The helper skips running or suspended apps and checks the local queue for unfinished background work. If it keeps skipping a closed app, reopen Dev and let the queue recover before pausing or finishing downloads. The helper never boots a device, uninstalls an app, or targets physical devices or store builds.

The helper selects a newer successful Package run from a push to `development` using the public GitHub API. Before downloading the app, it verifies the run’s signed Dev manifest with Apple CryptoKit and the public key in `crates/slint-app/src/updates/dev-public.der`. The repository, branch, build, run, commit and simulator artifact must match GitHub’s records.

The helper checks the size and SHA-256 of both ZIPs fetched through nightly.link before opening them. It checks the app signature, simulator platform, arm64 binary, Dev identifier and build number before installing in place. A missing manifest, verification failure or network error stops the helper. Rerun it once a signed build is available or the error is resolved.

Run the offline tests with `python3 scripts/update-ios-simulator.test.py`.

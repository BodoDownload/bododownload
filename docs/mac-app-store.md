# Mac App Store package

The Apple silicon App Store build requires macOS 12 or later and uses the same application ID as the direct macOS build, `com.bybodo.bododownload`. It runs inside the App Sandbox. Its data container and queue can differ from a direct installation. Test the two channels separately.

## Prepare the Mac

Use Xcode, the Apple silicon Rust target, Python 3, pnpm and the repository dependencies. Run `pnpm install --frozen-lockfile` in the repository root. For a distribution build, the keychain must contain the ByBodo team’s Apple Distribution and Mac Installer Distribution certificates with their corresponding private keys. The Mac App Store Connect provisioning profile must match the app ID and the signing certificate. Keep it outside the repository.

Build locally with an unused output path. Match the version to App Store Connect and increment the build number for each upload.

If more than one keychain holds a copy of the signing identity, set `KEYCHAIN_PATH` to the absolute path of the unlocked signing keychain. The script uses that keychain for both signatures and leaves the default keychain unchanged.

```sh
export MAC_APP_STORE_PROFILE="$HOME/.appstoreconnect/BodoDownload.provisionprofile"
export MAC_APP_STORE_ID=6846893668
export TAURI_UPDATER_PUBLIC_KEY="$(gh variable get TAURI_UPDATER_PUBLIC_KEY --repo BodoDownload/bododownload)"
python3 scripts/build-mac-app-store.py --version 0.1.0 --build 1 --output /tmp/BodoDownload-0.1.0.pkg
```

The script checks the profile, signing identities, bundle metadata, sandbox entitlements and package signature. It builds with `--no-default-features --features mac-app-store`, checks the dependency tree for the absence of the desktop updater, signs the app and runs `productbuild`. The script stops after local validation. App Store Connect upload, TestFlight distribution and review submission are separate actions.

To run Apple's server-side validation with a configured App Store Connect API key, use the signed package and the path to the private key.

```sh
xcrun altool --validate-app /tmp/BodoDownload-0.1.0.pkg \
  --api-key "$ASC_KEY_ID" --api-issuer "$ASC_ISSUER_ID" --p8-file-path "$ASC_KEY_PATH"
```

## Test the sandbox

Use an ad hoc build for local runtime checks. It uses a separate identifier and does not need distribution credentials.

```sh
python3 scripts/build-mac-app-store.py --sandbox-test --version 0.1.0 --build 1 --output /tmp/BodoDownload-test.app
open /tmp/BodoDownload-test.app
```

* Download a local HTTP fixture to Downloads, pause, quit and resume. Check the file’s contents and reveal it in Finder. The Downloads entitlement covers the default folder.
* Choose a folder outside Downloads with the native picker. Relaunch and resume there. The app stores security-scoped bookmarks in its private container and refreshes stale bookmarks. If permission was revoked, choose the folder again. A typed path alone cannot grant access.
* Pair a second device over the local network, send a small file and confirm that the permission prompt describes the operation. Outgoing connections support downloading. Incoming connections allow the paired device to contact the app.
* Check that Settings omits browser handoff. The store app does not ship or install a native messaging extension into browser profiles.
* Confirm that the App Store opens for [updates](updates.md). A version missing from Apple's regional listing cannot trigger a required prompt. Region selection uses the Mac’s locale, which can differ from the Apple account’s storefront.

Before submitting, test a signed build through TestFlight and check the listing, privacy disclosures, encryption answers and review notes in App Store Connect. Local signing checks cannot establish App Review acceptance.

See the [Tauri App Store guide](https://v2.tauri.app/distribute/app-store/), [Apple’s sandbox file access documentation](https://developer.apple.com/documentation/security/accessing-files-from-the-macos-app-sandbox), and [App Review Guidelines](https://developer.apple.com/app-store/review/guidelines/).

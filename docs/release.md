# Releases

`.github/workflows/release.yml` builds, signs and publishes BodoDownload. Releases run on `main`
on montana, the team's own Mac mini; pull requests that touch the release get a dry run on
GitHub's hosted runners.

| Platform | File | Signing |
| --- | --- | --- |
| Windows x64 | `bododownload-vX.Y.Z-windows-x64-setup.exe` (NSIS) | Authenticode through Azure Artifact Signing |
| macOS Apple Silicon | `bododownload-vX.Y.Z-macos-arm64.dmg` | Developer ID, notarized and stapled |
| Linux ARM64 | `bododownload-vX.Y.Z-linux-arm64.deb` | none |
| Android | `bododownload-vX.Y.Z-android-arm64.apk`, `bododownload-vX.Y.Z-android.aab` | the upload key; Play re-signs its installs |

## Cutting a release

1. Merge to `main` with every CI job green.
2. Actions → Release → Run workflow on `main`, with `tag` set to the new version (`v0.2.0`) and
   `dry_run` off: `gh workflow run release.yml --ref main -f tag=v0.2.0 -f dry_run=false`.
3. The workflow tags the commit it builds, builds every platform into a draft release, and
   publishes it once every file is attached. Google Play gets the AAB on the `PLAY_TRACK` track.

Releases start only this way. A pushed tag starts nothing: montana builds only workflow files from
`main`, and a tag's run would not be one.

`vX.Y.Z` becomes the version of every package. Android's versionCode is Tauri's
`X*1000000 + Y*1000 + Z`, so each new tag uploads a higher build to Play; a tag is never reused.
Nothing commits a version bump: the build stamps the tag's version into its own config.

A run with `dry_run` on builds any branch and publishes nothing; its files stay two days as the
run's artifacts. Re-running a release whose tag already names this commit finishes it; a tag that
names another commit stops the run. A pull request that changes the release files gets a dry run
too.

Signing turns on per platform as its secrets are set. A real release fails on a platform whose
signing is missing, so nothing ships half signed; a dry run builds it unsigned and warns.

## Settings

All on this repository (Settings → Secrets and variables → Actions). Set a secret straight from the
file, e.g. `gh secret set ANDROID_KEYSTORE_BASE64 < <(base64 -i release.keystore)`, so it never
passes through anything else.

| Name | Kind | What |
| --- | --- | --- |
| `ARTIFACT_SIGNING_PROFILE` | variable | Turns on Windows signing: `bybodo-public` |
| `ARTIFACT_SIGNING_TENANT_ID`, `ARTIFACT_SIGNING_CLIENT_ID`, `ARTIFACT_SIGNING_CLIENT_SECRET` | secrets | An Azure app registration with the Artifact Signing Certificate Profile Signer role on that profile (account `bybodo-signing`) |
| `MACOS_DEVID_P12_BASE64`, `MACOS_DEVID_P12_PASSWORD` | secrets | The Developer ID Application certificate and key, as a .p12 |
| `MACOS_NOTARY_KEY_BASE64`, `MACOS_NOTARY_KEY_ID`, `MACOS_NOTARY_ISSUER_ID` | secrets | An App Store Connect API key for notarization |
| `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD` | secrets | BodoDownload's upload key (below) |
| `PLAY_SERVICE_ACCOUNT_JSON` | secret | A Play Console service account allowed to release `com.bybodo.bododownload` |
| `PLAY_TRACK` | variable | `internal` (default), `alpha`, `beta` or `production` |
| `RELEASES_REPO`, `RELEASES_TOKEN` | variable, secret | Publish to another repository: `BodoDownload/releases`, with a token that may write to it |

### The Android upload key

The keystore is BodoDownload's own, made on 2026-12-11 (alias `bododownload`, RSA 4096, certificate
SHA-256 `C7:C7:CC:B7:55:1B:9D:3C:3F:4F:C7:99:C0:5D:F7:D9:B0:99:9F:69:40:7A:53:0D:CF:A1:17:BB:9A:9D:77:06`).
It lives only in the `ANDROID_*` secrets, which GitHub never shows again. Google Play can reset a lost
upload key, but an APK installed from the releases page updates only with this exact key. `src-tauri/gen/android/app/build.gradle.kts` reads it
from `key.properties` beside it; without that file the release build stays unsigned.

A release-signed APK does not install over a debug build (or the reverse): uninstall first, which
deletes the app's downloads folder.

### Google Play

Play takes the AAB only. The first one goes up by hand: create the app in the Play Console, upload
the first release's AAB to internal testing, and enroll in Play App Signing (Google holds the app
signing key; the keystore above becomes the upload key). Then give the service account release
rights on the app and set `PLAY_SERVICE_ACCOUNT_JSON`. From then on each release uploads its AAB
through `scripts/play-upload.sh`.

### App Store

No iOS app exists yet (`src-tauri/gen` has only Android), and a Mac App Store build needs the app
sandbox, which the LAN pairing and free choice of download folder don't pass unchanged. Both are
their own work before a store lane can be added here.

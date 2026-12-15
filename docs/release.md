# Releases

[Release](../.github/workflows/release.yml) publishes to [BodoDownload/bododownload](https://github.com/BodoDownload/bododownload/releases).
Only the final job on the Mac has permission to write repository contents. The Windows, macOS,
Linux, Android and extension builds hand it artifacts with a two-day retention period.

| Platform | Installer on bododownload.com | Publisher checks |
| --- | --- | --- |
| Windows x64 | `BodoDownload-windows-x64-setup.exe` | Authenticode through Azure Artifact Signing |
| macOS Apple silicon | `BodoDownload-macos-arm64.dmg` | Developer ID, notarization and stapling |
| Linux ARM64 | `BodoDownload-linux-arm64.deb` | Package version, no publisher signature |
| Android ARM64 | `BodoDownload-android-arm64.apk` | Release keystore signature, also used on the Play upload bundle |

Every release includes `BodoDownload-browser-extension.zip` and the same ZIP under a versioned
filename. The extension job runs its browser handoff tests and uses `scripts/package-extension.sh`
to stamp the release version without changing the extension ID. Direct desktop installers
also include the unpacked **BodoDownload Extension** folder. **Settings → Browser → Show folder**
reveals it for manual installation. Android and Mac App Store packages exclude it.
See [installation instructions](https://bododownload.com/#browser-extension).

The bundled extension and the Chrome Web Store item have separate IDs. The extension job
also produces a standalone `bododownload-vX.Y.Z-chrome-web-store.zip` Actions artifact
with the bundled key omitted. When the extension changes, upload that file to the existing
item `kkeibjlcjfamjfmbkabdkfihmlebfkjc` under **Package → Upload new package** and submit it
for review. Keep the ZIP from Releases for manual installs. The workflow never submits a
Chrome Web Store update. Both the browser registration and the app accept exactly these two origins.

Once the matching extension is published, set the optional Actions variable
`BODODOWNLOAD_CHROME_STORE_URL` to the canonical HTTPS Chrome Web Store detail URL.
The native app checks the host and extension ID against its native messaging registration.
Users still confirm installation in their browser. A missing or invalid listing keeps
manual setup available.

## Automatic releases

Every push to `main` queues one signed release on Montana, including pushes that only touch
the website or docs. Windows, macOS and Linux run the app checks in their build jobs. The
extension job tests handoff. All four app platforms and the extension must succeed before
publication. The previous release remains available if a check fails.

The next version comes from the highest stable Git tag. The workflow increments the patch
and carries 999 into the next minor, matching Android's version code. It embeds the version
at build time and tags the exact commit without another push to the branch. Development
version files stay unchanged. Updates are optional by default.

Publishers share one queue. Re-run failed jobs to finish an interrupted release. A retry
reuses an existing tag for the commit and rejects an ancestor of a newer release.

## Manual releases

Use **Release → Run workflow** to rehearse with `dry_run` enabled or select an explicit
higher tag for a minor or major release. Only `main` can publish. Keep all live platforms in
the release so existing latest-download links continue to work.

```sh
gh workflow run release.yml --ref main -f tag=v0.2.0 -f dry_run=true \
  -f platforms=all -f minimum_version=0.0.0
```

A failed selected build stops publication. The final job verifies downloaded artifacts, creates
the installer aliases, signs the updates and generates `SHA256SUMS`. It tags the exact commit,
uploads everything to a GitHub draft and then marks the release latest. A retry can finish a draft
for the same commit. A published tag cannot be reused. A v0 release has an Alpha label in the
title and supports GitHub’s latest download URLs.

After publication, check the [latest release](https://github.com/BodoDownload/bododownload/releases/latest)
and build the site with matching platform names. For example, run
`BODODOWNLOAD_PLATFORMS=windows,linux,android pnpm --filter bododownload-site build`.
Each card links directly to `releases/latest/download/<installer>` on the main repository.
The browser needs no API call or JavaScript to start the download.

## Update policy

The release contains [Tauri update files](https://v2.tauri.app/plugin/updater/) alongside the
installers. `latest.json` maps each published platform to a versioned URL such as
`releases/download/v0.1.0/bododownload-v0.1.0-windows-x64-setup.exe`. The Mac updater uses
`bododownload-v0.1.0-macos-arm64.app.tar.gz`, created from the app inside the verified DMG.
The signer checks the desktop payload signatures and `latest.json.sig` against the public key
embedded in the builds. The updater key is separate from the operating system publisher keys.

The `minimum_version` input sets the signed `minimumVersion` field. Leave it at `0.0.0` for
optional updates. To require an upgrade for installs older than 0.2.0, set it to `0.2.0` on
that and subsequent releases. It cannot exceed the new release version. An omitted platform
receives no update offer. See [app update behavior](updates.md).

Run `node --test scripts/sign-release.test.mjs` to exercise signing with disposable keys.

## Repository settings

Set these in GitHub under Settings → Secrets and variables → Actions. Back up the signing
keys securely before adding secrets. GitHub does not show secret values again.

| Name | Kind | Purpose |
| --- | --- | --- |
| `TAURI_UPDATER_PUBLIC_KEY` | variable | Contents of the Tauri signer’s public key file |
| `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | secrets | Encrypted private key contents and password, used only in the publish job |
| `ARTIFACT_SIGNING_PROFILE` | variable | Certificate profile in the `bybodo-signing` account |
| `ARTIFACT_SIGNING_TENANT_ID`, `ARTIFACT_SIGNING_CLIENT_ID` | variables or secrets | Microsoft Entra tenant and application IDs |
| `MACOS_DEVID_P12_BASE64`, `MACOS_DEVID_P12_PASSWORD` | secrets | The Developer ID Application certificate and key as a .p12 |
| `MACOS_NOTARY_KEY_BASE64`, `MACOS_NOTARY_KEY_ID`, `MACOS_NOTARY_ISSUER_ID` | secrets | App Store Connect API key for notarization |
| `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD` | secrets | BodoDownload’s upload key |
| `PLAY_SERVICE_ACCOUNT_JSON` | secret | Optional Play Console service account for `com.bybodo.bododownload` |
| `PLAY_TRACK` | variable | `internal` (default), `alpha`, `beta` or `production` |

### Windows signing

Grant the Entra app the Artifact Signing Certificate Profile Signer role on the certificate profile.
Configure a [federated credential](https://docs.github.com/en/actions/reference/security/oidc) with
issuer `https://token.actions.githubusercontent.com` and audience `api://AzureADTokenExchange`.
The subject must match the repository’s current immutable subject prefix plus
`:ref:refs/heads/main`. Check it with this read-only request.

```sh
gh api repos/BodoDownload/bododownload/actions/oidc/customization/sub \
  --jq '.sub_claim_prefix + ":ref:refs/heads/main"'
```

The Windows job requests a fresh GitHub token immediately before signing each file.
[Microsoft’s signing client](https://learn.microsoft.com/en-us/azure/artifact-signing/how-to-signing-integrations)
uses `WorkloadIdentityCredential`. The token file is removed after each operation.

### The Android upload key

The release keystore signed the APK in [run 49162340103](https://github.com/BodoDownload/bododownload/actions/runs/49162340103)
with certificate SHA-256 `92:97:CA:2C:7F:AF:5C:A3:6A:A3:A2:6B:1B:C6:F4:95:03:BD:A2:16:60:B7:E8:88:44:14:A6:65:81:20:C6:98`.
An APK installed from GitHub needs the same certificate for future updates. The Android build
reads `key.properties` beside `src-tauri/gen/android/app/build.gradle.kts`. A release-signed APK
cannot replace a debug build. Uninstalling a debug build deletes the app’s downloads folder.

### Google Play

Play takes the AAB only. Create the app in the Play Console, upload
the first release's AAB to internal testing, and enroll in Play App Signing (Google holds the app
signing key and the keystore above becomes the upload key). Then give the service account release
rights on the app and set `PLAY_SERVICE_ACCOUNT_JSON`. From then on each release uploads its AAB
through `scripts/play-upload.sh`.

### App Store

Use the [Mac App Store build guide](mac-app-store.md) for the sandboxed store build.
The GitHub release uses the Developer ID build. Build iPhone and iPad releases using the [iOS guide](ios.md).

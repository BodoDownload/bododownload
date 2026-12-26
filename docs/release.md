# Releases

[Release](../.github/workflows/release.yml) publishes to [BodoDownload/bododownload](https://github.com/BodoDownload/bododownload/releases).
Only the final job on the Mac has permission to write repository contents. The Windows, macOS,
Linux, Android and extension builds hand it artifacts with a two-day retention period.

| Platform | Installer alias on GitHub Releases | Publisher checks |
| --- | --- | --- |
| Windows x64 | `BodoDownload-windows-x64-setup.exe` | Authenticode through Azure Artifact Signing |
| macOS Apple silicon | `BodoDownload-macos-arm64.dmg` | Developer ID, notarization and stapling |
| Linux x64 | `BodoDownload-linux-x64.deb` | Package version, `amd64` metadata and x86-64 executable |
| Linux ARM64 | `BodoDownload-linux-arm64.deb` | Package version, `arm64` metadata and AArch64 executable |
| Android ARM64 | `BodoDownload-android-arm64.apk` | Release keystore signature, also used on the Play upload bundle |

Use [development builds](development.md) to test Linux x64 and the standalone [CLI](cli.md). Their stable assets will appear after the first approved release containing these changes.

Selecting Linux builds both DEBs. [Package verification](../scripts/verify-linux-deb.sh) checks the package ID, bundled extension, Debian architecture and executable architecture. The DEBs have no publisher signature. The signed update feed uses `linux-x86_64` for x64 and `linux-aarch64` for ARM64.

The CLI ships separately for `windows-x64`, `macos-universal`, `linux-x64` and `linux-arm64`. The release job signs each versioned archive (`bododownload-vX.Y.Z-cli-<platform>`) and creates its `BodoDownload-cli-<platform>` alias. Both filenames end in `.zip` for Windows or `.tar.gz` for Linux and macOS. The detached signature belongs to the versioned archive. CLI updates are manual and stay outside the desktop update feed.

Every release includes `BodoDownload-browser-extension.zip` and the same ZIP under a versioned
filename. The extension job runs its browser handoff tests and uses `scripts/package-extension.sh`
to stamp the release version without changing the extension ID. Direct desktop installers
also include the unpacked **BodoDownload Extension** folder. **Settings → Browser extension → Show folder**
reveals it for manual installation. Android and Mac App Store packages exclude it.
See [installation instructions](https://bododownload.com/#browser-extension).

The bundled extension and the Chrome Web Store item have separate IDs. The extension job
also produces a standalone `bododownload-vX.Y.Z-chrome-web-store.zip` Actions artifact
with the bundled key omitted. The [Stores workflow](../.github/workflows/stores.yml) builds
that same package from the published commit, checks its manifest and submits changes to the
[existing Chrome Web Store item](https://chromewebstore.google.com/detail/bododownload/kkeibjlcjfamjfmbkabdkfihmlebfkjc).
Keep the ZIP from Releases for manual installs. Both the browser registration and the app
accept exactly these two origins.

Set the Actions variable
`BODODOWNLOAD_CHROME_STORE_URL` to the canonical HTTPS Chrome Web Store detail URL.
The native app checks the host and extension ID against its native messaging registration.
Users still confirm installation in their browser. A missing or invalid listing keeps
manual setup available.

## Automatic releases

Every push to `main` queues one signed release, including pushes that only touch
the website or docs. Windows, macOS and Linux run the app checks in their build jobs. The
extension job tests handoff. All app builds, CLI packages and the extension must succeed before
publication. The previous release remains available if a check fails.

### Waiting for store approval

During review, push only to `development` for [tester builds](development.md). A deliberate
push to `main` queues the production update. These checks take effect when the workflows
reach `main`. The release queue never merges branches or publishes a development build.

Before building and again before tagging, Release asks Stores to run in `status` mode on
the same main commit. The check uses the store workflow's existing Google identities. It
requires all three review jobs to succeed. A stale commit, a skipped check, an API error or
an unknown state holds publication. Release waits up to about seven minutes for a status check that is
queued behind another one, and holds if it does not finish. The same checks protect all store writes, including
listing updates, scheduled retries and manual repairs. To inspect reviews alone after installation,
run `gh workflow run stores.yml --ref main -f only=status`. This mode cannot submit anything.

| Store | Evidence required |
| --- | --- |
| Apple | Both iOS and macOS have a version ready for distribution and no other active version. A processed TestFlight build alone cannot clear review. |
| Google Play | Every active release on every track is published. The dedicated bot opens an empty edit to enumerate tracks and discards it without committing. Avoid concurrent edits from that account. |
| Chrome | The expected item is published with no competing submission, warning or unresolved upload. |
| Microsoft | With Partner Center configured, the draft is ready with no ongoing submission ID. This checks for ongoing work. It cannot certify the result of a past submission. With no settings the store is excluded. With only the product ID the summary reports that the API is not connected and releases continue, so check Partner Center by hand. Any other partial configuration blocks. |

One draft has an exception. If a run stops halfway, for example during an Apple outage, it can leave
an App Store version for the latest public release that was never submitted. The scheduled run
finishes that draft once every other store is clear, and starts nothing else in the same run. It must be
the only version beside the live one, hold that release's exact build and share its submission with
nothing else. Release's own check and manual runs still hold on it. See
[interrupted submissions](apple-review.md#interrupted-submissions).

An approval awaiting manual publication still holds the next rollout. Resolve any rejection,
draft, export answer or managed publication in the store console. The checks never withdraw
a submission. They cover app releases. Unrelated listing or policy changes can still require
manual attention.

Every six hours Stores checks again. This scheduled run passes while a store is still reviewing and
lists that store as `Waiting`, so a long review sends no failure emails. It submits nothing until every
store is clear. A rejection, a draft, an approval that waits for you or a failed check still fails it.
Release's own check and manual runs fail for any review.

If main is ahead of the latest public tag and no interrupted App Store draft is waiting, only the
current commit's original push run with a failed review step can be replayed. A replaced
commit, failed build, failed signing job, cancellation or manual run is ineligible. A retry
repeats the checks and builds. [GitHub limits reruns to 30 days](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs).
After that, deliberately queue a new update. With no newer commit, Stores reconciles
the published release as usual. Release and store writes share one publication queue.

### Where `main` runs

The repository variable `CI_RUNNERS` picks the runners for `main`. Unset or `montana` uses
Montana, with one exception. Linux x64 always builds on GitHub's `ubuntu-24.04` because
Montana's Linux runners use ARM64. `github` moves every Release, Stores, Package, Verify and Site job to GitHub's
hosted runners, with the same signing and store steps. Pull requests always use hosted runners.

```bash
gh variable set CI_RUNNERS -R BodoDownload/bododownload --body github   # hosted runners
gh variable set CI_RUNNERS -R BodoDownload/bododownload --body montana  # back to Montana
```

A run picks its runners when it starts, so switch before pushing or re-running.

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
gh workflow run release.yml --ref main -f tag=v0.2.0 -f dry_run=true -f platforms=all
```

For a specifically authorized production operation, `scripts/release.sh release vX.Y.Z`
dispatches a full release, and `scripts/release.sh stores apple` dispatches a separate
store repair. Append `--force` only with explicit authorization to bypass the cross-store
hold for that one operation. This sets the manual workflow's `force` input. It never changes
Git history, bypasses signing, tests or version checks, disables the store uploader's own
safeguards, or persists to a later run. Pushes and scheduled runs always check reviews. A manual
release does not start store work, so follow it with `scripts/release.sh stores all`.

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

## What's new

Every release lists what changed. [`scripts/whats-new.mjs`](../scripts/whats-new.mjs) reads
the commits since the latest published release that touch the app (`crates`, `src`, `src-tauri`,
`browser`, `Cargo.*`) and uses their subject lines. Website, docs and CI commits are left out.
A release without app changes says “Performance and reliability improvements.” If a release fails
after its tag was created, nobody received it, so the next release lists its changes too. The run
stops if GitHub cannot name the latest release.

To write a release's notes by hand, add bullet lines to [`store/whats-new.md`](../store/whats-new.md)
in the same push. Only the lines that push adds count, so a line left in the file never ships
twice, and they replace the commit subjects of that release only. The notes go to:

- the GitHub release, above the install instructions, with a link to the full comparison
- Google Play, in the listing's default language, trimmed to Play's 500 characters
- App Store What's New for iPhone, iPad and Mac

A store skips the releases that reach it while it's reviewing an earlier one. So Google Play's
notes cover everything since the release its track shows, and the App Store's since the version
it shows, not just the newest push. They list one release at a time, newest first, so Play's limit
drops the oldest changes. A draft version renamed for a newer build gets the new text.

Each store drops lines that name another platform, which App Review rejects. The Release run
summary previews the notes before anything is published. Run `node scripts/whats-new.mjs
github v0.1.7 HEAD` to see them locally. Add `published` to start from the latest published release
as the workflow does. Without it, the range starts at the previous stable tag.

## Update policy

The release contains [Tauri update files](https://v2.tauri.app/plugin/updater/) alongside the
installers. `latest.json` maps each published platform to a versioned URL such as
`releases/download/v0.1.0/bododownload-v0.1.0-windows-x64-setup.exe`. The Mac updater uses
`bododownload-v0.1.0-macos-arm64.app.tar.gz`, created from the app inside the verified DMG.
The signer checks the desktop payload signatures and `latest.json.sig` against the public key
embedded in the builds. The updater key is separate from the operating system publisher keys.

[`store/minimum-version`](../store/minimum-version) sets the signed `minimumVersion` field of every
release, including automatic ones. `0.0.0` keeps updates optional. To require an upgrade for installs
older than 0.2.0, commit `0.2.0` once the [stores have rolled it out](updates.md#requiring-an-update).
It stays required until the file changes. The `minimum_version` input of a manual run can raise the
minimum for that release only, never lower it, so commit the same version to keep it. The version job
resolves the minimum once and the publish job signs that value. A missing or malformed file, or a
minimum above the new release version, stops the release. An omitted platform receives no update
offer. See [app update behavior](updates.md).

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
| `PLAY_INTERNAL_READY` | variable | Deliver to the app's internal testing track when set to `true` |
| `PLAY_PRODUCTION_READY` | variable | Switch delivery to production after Play Console setup. Takes precedence over internal testing |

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

## Store submissions

After a successful push release, [Stores](../.github/workflows/stores.yml) verifies the newest
public release tag against the trusted commit on main. After the shared approval check, each configured store runs independently.
Missing configuration appears in the job summary. An API error fails its job and leaves the
direct downloads available. GitHub rechecks reviews every six hours. For a repair, run `gh workflow run stores.yml
--ref main -f only=chrome` or select `apple`, `play`, `microsoft` or `all`. No new app tag is made.

- **Chrome** uses the [Web Store API](https://developer.chrome.com/docs/webstore/using-api).
  It checks the published version, skips unchanged extension code and defers while Google
  is reviewing another version. A new package requests automatic publication after approval.
  A policy warning, rejection, unexpected item or staged submission stops the job. It never
  cancels a review. Do not edit a draft on the same item while a release runs.
- **[Google Play](google-play.md)** checks the SHA-256 digest of the public AAB before
  uploading it to the configured track. Production requires separate activation.
- **[Apple](apple-review.md)** signs iPhone and iPad together and macOS separately. With signing
  configured, every release uploads builds. Review waits for the export answer.
  Scheduled checks resume review for existing uploads, including an
  [interrupted draft](apple-review.md#interrupted-submissions). A new build needs a release or repair run.
- **[Microsoft Store](microsoft-store.md)** uses a separate signed installer containing
  the offline WebView2 runtime. The direct update stays small.

### Store listings and pictures

Like the builds, the store pages ship from the repository:

- [`store/screenshots/`](../store/screenshots) holds one folder per device, `01.png`, `02.png`, …
  in the order the store shows them: `iphone` (1320 × 2868), `ipad` (2752 × 2064), `mac`
  (2880 × 1800), `play-phone` (1080 × 1920), `play-tablet` (2752 × 2064) and `chrome`
  (1280 × 800). Every image is an 8-bit RGB PNG with no alpha.
  `scripts/store-screenshots.py` puts the current app into every picture except Chrome's.
- [`store/play/listing.json`](../store/play/listing.json) is the Google Play listing: title, short and
  full description, contact details, the 512 × 512 icon, the 1024 × 500 feature graphic and which
  screenshot folders fill each image type. Every Stores run that reaches Play delivers the build
  and then runs [`scripts/play-listing.mjs`](../scripts/play-listing.mjs). It changes only what differs,
  and an image type that differs is uploaded again in order, since Play can't reorder. While Play
  reviews a release, the listing waits for a later run and the job shows a warning.
- [`store/review-notes/`](../store/review-notes) holds App Review's notes for each Apple platform.
  Each submission sends them. The reviewer contact stays in App Store Connect, out of the
  repository, and a new version copies it from the version the store shows.
- `store/chrome/` keeps the Chrome Web Store's 440 × 280 tile and 1400 × 560 marquee. The Web
  Store API has no image upload, so those and `store/screenshots/chrome` go up in the dashboard.

The next authorized Stores run can upload changes to `store/` on main. The App Store screenshots
in the folders are the ones App Store Connect shows today, uploaded once by hand.

### Google authorization

The Google Cloud project `bododownload` uses [Workload Identity Federation](https://cloud.google.com/iam/docs/workload-identity-federation-with-deployment-pipelines).
The provider `bodo-releases/github` checks the numeric GitHub owner and repository IDs,
`stores.yml@refs/heads/main`, the event and the GitHub environment. The `chrome` and `play`
environments can each impersonate only their own service account. Tokens stay in the submitting
step. No Google key file is needed. Keep the Chrome publisher's service account set to
`chrome-publisher@bododownload.iam.gserviceaccount.com`. Google's publisher permission
applies to all its items. The uploader is pinned to the BodoDownload item and publisher ID.

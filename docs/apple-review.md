# Automated App Review

The [Apple review action](../.github/actions/apple-review/action.yml) uses one iOS build for iPhone and iPad and a separate sandboxed Apple silicon package for the Mac App Store. Both target BodoDownload `6847893656`, bundle `com.bododownload.client`, team `J4S8Q93R7C`. The [direct macOS release](release.md) still uses Developer ID and notarization.

## Set up once

In [App Store Connect](https://appstoreconnect.apple.com/apps/6847893656), open the existing app under ByBodo Inc. and prepare its iOS and macOS platform records. Both platforms share this record. Do not create a second app or reuse a BodoVPN identifier. Complete the agreements, pricing, territories, age rating, privacy information, descriptions, screenshots, copyright and review contact information. Leave the first version in Prepare for Submission without a build, or use an already distributed version. The action can align an empty first draft with the release tag. It preserves the listing metadata and scheduled release dates. It selects automatic release after approval on new and unscheduled editable versions.

Create a dedicated [team API key](https://developer.apple.com/documentation/appstoreconnectapi/creating-api-keys-for-app-store-connect-api) with the App Manager role. Keep all credentials in GitHub Actions secrets. Encode files as single-line base64, including the complete PEM for the API key. Never place these files in the repository.

| Secret | Value |
| --- | --- |
| `ASC_KEY_ID`, `ASC_ISSUER_ID`, `ASC_KEY_BASE64` | Team key ID, issuer ID and encoded private `.p8` file |
| `APPLE_DISTRIBUTION_P12_BASE64`, `APPLE_DISTRIBUTION_P12_PASSWORD` | Apple Distribution certificate and private key exported together, plus the export password |
| `IOS_APP_STORE_PROFILE_BASE64` | iOS App Store Connect distribution profile matching the app and certificate |
| `MAC_APP_STORE_PROFILE_BASE64` | Mac App Store Connect distribution profile matching the app and certificate |
| `MAC_INSTALLER_P12_BASE64`, `MAC_INSTALLER_P12_PASSWORD` | Mac Installer Distribution certificate with its private key and export password |

Signing and upload can run before the listing is ready. Leave the export answer unset to
upload without submitting for review. This mode waits for Apple to process
the build and leaves the encryption declaration, app version and review queue untouched.
Complete the listing and confirm the export determination before enabling review. Once a version is
live on both platforms, the next scheduled check can submit the current upload without rebuilding, as
long as every store is clear and main has no newer release waiting. The first version of a platform
always holds the [review check](release.md#waiting-for-store-approval), so it needs an authorized
manual run with `--force`.

Use these GitHub Actions variables.

| Variable | Value |
| --- | --- |
| `TAURI_UPDATER_PUBLIC_KEY` | Existing public key for signed minimum-version policies |
| `APPLE_USES_NON_EXEMPT_ENCRYPTION` | The team's [export compliance determination](https://developer.apple.com/help/app-store-connect/manage-app-information/overview-of-export-compliance/), explicitly `true` or `false`. There is no default. |
| `APPLE_ENCRYPTION_DECLARATION_ID` | If applicable, the ID of an approved encryption declaration belonging to this app |

The Stores workflow writes What's New from the release's commits ([release notes](release.md#whats-new)) and fills blank What's New fields in each localization. Keep the export answers current when the app changes. Renew expiring certificates and profiles together. Resolve Apple requests for new disclosures, agreements or changes after rejection in App Store Connect.

## How a release proceeds

The action expects a trusted main checkout with Node and the repository toolchain. For `platform: ios` use the `aarch64-apple-ios` Rust target. For `platform: macos` use `aarch64-apple-darwin`. The workflow passes the matching profile secret as `APPLE_PROFILE_BASE64`. Pass the release version without its leading `v`.

1. The action checks the listing and looks up the exact platform, version and build. The build is deterministic. For example, `0.1.2` becomes `1.10.2` by splitting the Android version code into groups of two decimal digits from the right and adding one to the first group. Reserve this numbering for release builds.
2. If the build is absent, the macOS runner signs an [iOS archive](ios.md) or runs the [Mac App Store packager](mac-app-store.md). The signing keychain is temporary. Xcode's `altool` validates and uploads the signed package. The API key stays out of compilation.
3. The action checks processing every 20 seconds for up to ten minutes. Failed or ambiguous builds, API errors, conflicting metadata and unexpected review items fail the job. The action only submits the chosen version and verifies the attached build again before submitting.
4. [Apple allows one app version under review per platform](https://developer.apple.com/help/app-store-connect/manage-submissions-to-app-review/overview-of-submitting-for-review/). Another version can enter review [after distribution](https://developer.apple.com/help/app-store-connect/update-your-app/create-a-new-version/). A slow upload or an earlier review yields a `deferred` warning and job summary. An existing review stays intact.
5. The scheduled retry checks the latest released version once the [review check](release.md#waiting-for-store-approval) passes. If several pushes arrive during a review, newer releases can supersede older queued uploads. A retry requires only Node, the API credentials and metadata variables. It never signs or uploads another copy. `submitted` and `already-submitted` describe App Store Connect state. Apple still decides approval and distribution.

## Interrupted submissions

If Apple returns a server error or does not answer, the action waits and starts again from Apple's current state, up to four times in one run with 15 to 60 seconds between tries. A write whose answer was lost is found and kept, so a build is uploaded once and a version is submitted once. An answer that rejects the request, such as missing metadata, fails the job at once.

If Apple stays unavailable, the run can leave a version that was never submitted. The next scheduled run finishes it when all of these are true:

- The version belongs to the latest public release and holds that release's exact build.
- It is the only version beside the live one and is still in `PREPARE_FOR_SUBMISSION` or `READY_FOR_REVIEW`.
- There is no open review submission, or only one draft submission that is empty or holds just this version.
- The other Apple platform and every other store are clear.

This also works after main has moved on, because the draft would hold the newer release. That release continues after Apple approves the version. Any other draft holds all releases until you resolve it in App Store Connect. To finish sooner, choose **Re-run failed jobs** on the interrupted Stores run.

Run `node --test scripts/apple-review.test.mjs scripts/store-review.test.mjs` for offline API fixtures. The action uses Apple's [App Store Connect API](https://developer.apple.com/documentation/appstoreconnectapi) and [team JWT authentication](https://developer.apple.com/documentation/appstoreconnectapi/generating-tokens-for-api-requests).

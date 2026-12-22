# Google Play releases

The [release workflow](release.md) uses the signed Android App Bundle
for `com.bododownload.client`. A production submission requests a full rollout after approval.
Google controls review timing. With [managed publishing](https://support.google.com/googleplay/android-developer/answer/9859654?hl=en)
enabled, an approved release still needs someone to publish it in Play Console.

## One-time setup

1. Create the app in Play Console. Enroll in Play App Signing and upload the first signed
   AAB using the [Android upload key](release.md#the-android-upload-key). Complete the store
   listing, declarations, required tests and production access steps. Finish the initial
   publication in the Console. Google's [edits API](https://developers.google.com/android-publisher/edits)
   requires an existing app and leaves legal consents to the account holder.
2. Enable the [Google Play Developer API](https://developers.google.com/android-publisher/getting_started)
   in Google Cloud. Invite `play-publisher@bododownload.iam.gserviceaccount.com` in Play Console under
   **Users and permissions**. Limit its [permissions](https://support.google.com/googleplay/android-developer/answer/9844686?hl=en)
   to BodoDownload, granting app information access and **Release to production, exclude
   devices, and use Play App Signing**.
3. Verify the [keyless Google connection](release.md#google-authorization). The workflow requests
   a short-lived Android Publisher token for the `play` environment. To keep internal testing
   current while finishing the public listing, grant **Release apps to testing tracks** for
   BodoDownload and set `PLAY_INTERNAL_READY` to `true` after the first internal release.
   This uses the existing internal track and tester list. If Play cannot identify exactly
   one internal track, the upload stops.
4. In **Publishing overview**, clear any unrelated changes ready to send for review. Set the
   GitHub Actions repository variable `PLAY_PRODUCTION_READY` to `true` to enable production
   submissions. Production takes precedence over internal testing. Disable both variables
   before staging unrelated Console work and leave them off until those changes are cleared.

**Google batches changes.** [Committing an edit](https://developers.google.com/android-publisher/concurrency-considerations)
also submits changes ready for review from the Console. The API can identify pending releases
on other tracks but cannot isolate the AAB from unrelated listing or policy edits. Avoid
editing the app in Play Console during a submission.

## Updates only through Play

Play's [Device and Network Abuse policy](https://support.google.com/googleplay/android-developer/answer/16559646)
forbids an app from updating itself any other way. Google rejected 0.1.13 for it. That build offered
the APK on GitHub unless Android named Play as the installer, and reviewers install it another way.

The AAB comes from the `play` flavor and the APK from `universal`. Only `universal` has the
`DIRECT_UPDATES` manifest entry that allows the app to offer an APK. Without it, updates open the Play
listing. The release job stops if the AAB has that entry or can install packages. Never upload a
bundle built from `universal`.

## What happens during a release

Each release carries its [What's new](release.md#whats-new) in the listing's default
language, limited to 500 characters.

The uploader checks for pending releases across tracks before it uploads a new build. If an
earlier release is in review or awaiting publication, it defers the submission. Google's
[`edits.commit`](https://developers.google.com/android-publisher/api-ref/rest/v3/edits/commit)
with `ERROR_IF_IN_REVIEW` also protects a review that starts after the initial check.

The [store listing](release.md#store-listings-and-pictures) follows in a separate edit after the build,
so its review cannot hold back the build from the same release. If the build is deferred, the listing
is left alone. If the build is in review, Play refuses the listing change and a later run repeats it.

The job checks the [release lifecycle](https://developers.google.com/android-publisher/api-ref/rest/v3/applications.tracks.releases)
for the exact Android version code. Production requires Play to report `IN_REVIEW`,
`APPROVED_NOT_PUBLISHED` or `PUBLISHED`.

For internal testing only, Play can accept the bundle and return HTTP 403 on the
release status request. In that case, the job reads the [active track](https://developers.google.com/android-publisher/api-ref/rest/v3/edits.tracks)
and the bundle SHA-256 from a fresh edit and discards that edit. It reports internal
delivery with review status unavailable only when both the completed rollout's sole
version code and the bundle digest match. It never repeats a matching upload.

## Retries and failures

Retry with the original signed AAB and tag. The uploader compares the Android version code
and [SHA-256 reported by Play](https://developers.google.com/android-publisher/api-ref/rest/v3/edits.bundles).
It reuses the identical bundle and skips submission if that build has already reached review.
A different bundle with the same code or a superseded tag fails.

| Exit | Meaning | Action |
| --- | --- | --- |
| `0` | Play confirms the build reached review or later | Check Publishing overview if managed publishing is enabled. |
| `75` | Another release is under review or awaiting publication | Let the next scheduled attempt retry. Publish any approved release held for manual publication when ready. |
| `1` | Submission failed or could not be verified | Check the job log and Publishing overview. Resolve draft, staged or rejected releases and check service account access before retrying. |

After a rejection, Google can require manual submission. If the job reports that requirement,
check whether the build appears in Play Console. Add the signed AAB if needed, resolve the
rejection, check all pending changes, then select **Send for review** in Publishing overview.

The listing script uses the same exit codes. It stops on any failed read. Only a 404 means that
Play has no listing in that language yet.

Run `node --test scripts/play-upload.test.mjs scripts/play-listing.test.mjs` to exercise both locally.
The tests use a fixture token and mocked Google APIs.

# Microsoft Store updates for Windows x64

BodoDownload uses the [Microsoft Store MSI/EXE submission API](https://learn.microsoft.com/en-us/windows/apps/publish/store-submission-api).
Microsoft fetches a signed installer from a versioned GitHub release URL.
[Store updates](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msi/publish-update-to-your-app-on-store)
give new customers the latest certified installer. Existing installations continue to use
the [app updater](updates.md).

## Set up Partner Center

1. Use the BodoDownload **MSI/EXE** product. Microsoft requires the first publication in
   [Partner Center](https://learn.microsoft.com/en-us/windows/apps/publish/msstore-dev-cli/overview-exe),
   including the age ratings and Store listing. Record its Partner Center product GUID.
2. Set the GitHub Actions variable `MICROSOFT_STORE_PRODUCT_ID` to that GUID. The Windows
   job can now bundle the offline installer alongside the regular installer. For the first
   publication, use the versioned `bododownload-vX.Y.Z-windows-x64-store-setup.exe` URL
   from a signed GitHub release. Keep the asset available and unchanged after submission.
   With only this setting, release checks report `product set, API not connected` and let
   releases continue. They cannot see the first certification, so follow it in Partner Center
   and hold releases yourself until it finishes.
3. Configure one x64 EXE package with this repository's GitHub Releases URL, its supported
   languages and the [NSIS silent argument](https://v2.tauri.app/distribute/microsoft-store/)
   `/S` (uppercase). Indicate that a switch is required for silent installation.
   Check a clean offline installation before submitting the first release.
4. Associate an Entra application with the seller account and assign the Manager role
   as described in [Microsoft's API prerequisites](https://learn.microsoft.com/en-us/windows/apps/publish/store-submission-api#step-1-complete-prerequisites-for-using-the-microsoft-store-submission-api).
   Configure these additional GitHub Actions settings for automated updates. Set all four
   together. Release checks hold every store while some of them are missing.

| Setting | Kind | Value |
| --- | --- | --- |
| `MICROSOFT_STORE_SELLER_ID` | Variable | Partner Center seller ID |
| `MICROSOFT_STORE_TENANT_ID` | Variable | Entra directory GUID |
| `MICROSOFT_STORE_CLIENT_ID` | Variable | Entra application GUID |
| `MICROSOFT_STORE_CLIENT_SECRET` | Secret | Entra client secret value. Rotate before expiration. |

The Store account and the Windows code signing profile have separate permissions.
**Keep the Partner Center draft free of other edits.** Although the script patches
only the x64 package URL, Microsoft's submit operation includes the entire current draft.

## Release behavior

[The Windows helper](../scripts/microsoft-store-build.ps1) bundles the existing app with
WebView2 in `offlineInstaller` mode to meet [Microsoft's package requirements](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msi/app-package-requirements).
It checks the version and Authenticode signatures of the installer and verifies the
signatures on the embedded app and WebView2 runtime. The regular installer keeps its
existing filename and update URL.

After publication, `node scripts/microsoft-store.mjs "$TAG"` checks the latest public
GitHub release for the exact offline installer. If `GH_TOKEN` is set, only that GitHub request
carries it. The script checks Partner Center readiness,
patches the package URL, commits the package and checks upload status up to 60 times.
It verifies the saved package before submitting and reports the submission ID and initial
status. `INPROGRESS` means Microsoft has accepted the submission for processing.
Check Partner Center for the final certification result.

If Microsoft reports an active submission ID, the script posts a notice and defers the
update. The scheduled retry checks the latest release every six hours. It can skip
intermediate releases while certification is in progress.
If the draft already references the requested URL, the script warns and skips the duplicate.
Check the submission history and finish any interrupted draft in Partner Center. An error
after the submit request can leave a valid submission in progress.

Run `node --test scripts/microsoft-store.test.mjs` for the offline API fixtures.

# BodoDownload product and engineering architecture

BodoDownload is a local-first download manager for large files and busy queues. The alpha pairs a Rust transfer engine with Tauri 2, Svelte 5 and TypeScript across desktop, Android and iOS. Bits UI is the production component choice for accessible interactive primitives. The production engine adds parallel HTTP requests when they improve throughput, keeps application-owned transport buffers bounded and reopens a partial file only when it can validate the remote representation. Windows, macOS and Linux are the desktop release targets. Android and iOS share the phone layout and dock. The [iOS build](ios.md) supports foreground transfers. The repository alpha is the first implementation slice. The production contracts, budgets and release criteria below define the work that follows it.

## Product decisions from IDM and ByBodo

Use the familiar IDM workflow: add a URL, see it in a queue, pause or resume it, and inspect a transfer when needed. Make **Add URL** and the current row action easy to find. Show progress without opening another window. The byte coverage is available from the same queue. The interface has its own layout, typography, and status language. [IDM main dialog and download workflow](https://www.internetdownloadmanager.com/support/using_idm/using_idm.html)

BodoVPN and BodoBazi carry their own visual identities within ByBodo. Carry forward the company’s working conventions for BodoDownload: shared UI primitives instead of view-specific controls, one set of product behaviors across platforms, short app copy, pnpm for frontend work, and rendered checks at phone, desktop, and large desktop widths. Build in localization and bidirectional layout support before desktop beta. Keep the prototype English and prepare both English and Persian strings during localization work. The app owns an original visual system for transfer management.

One queue and the actions it needs are the product. Browser handoff is opt-in: the extension offers each download, and the user confirms it in the app. Leave schedulers, custom category trees, multiple queues, media capture, and account sync outside the release plan. A later feature needs a measured user problem before it gets space in the UI.

## Release sequence

| Stage | Deliverable | Exit criterion |
|---|---|---|
| Desktop alpha | Paste a direct HTTP(S) link, start, see file and queue progress, pause or cancel, resume supported transfers, reveal completed files. Demonstrate a real parallel transfer against a controlled test server. | Build and exercise the normal app entry point on the development Mac. Record exactly which controls and recovery tests pass. |
| Desktop beta | Hardened restart recovery, accessible row controls, measured transfer defaults, signed desktop builds, and redacted diagnostics. | Install and upgrade on clean Windows, macOS and Linux machines. The fault and performance gates below pass. |
| Desktop 1.0 | Stable download and update channels, translated strings infrastructure, accessibility pass, documented OS support, release runbook. | Signed artifact and downgrade-recovery rehearsal, public support matrix with evidence. |
| Mobile beta | Add from the share sheet, manage the queue, use native background transfer and storage permissions, export completed files. | Signed-device lifecycle and storage tests, with honest capability labels for each OS. |

Release 1.0 centers on direct file URLs and same-origin redirects that pass policy. Media extraction, DRM, torrents, automatic website scraping, third-party account sync and multi-device queues are separate product decisions. Users can use the core with no account or hosted service. The only planned BodoDownload network traffic apart from selected transfers is checking the signed update channel. Crash reporting is opt-in if added. The working product identity is **ByBodo Inc.**, with the app/display name **BodoDownload**. The alpha sets `com.bododownload.client` as its bundle ID. Confirm its availability in the distributor accounts before the first signed release.

## What the alpha exposes

The repository organizes the download engine in `crates/engine`, the desktop host in `src-tauri` and the interface in `src`. Tauri opens a single primary window and exposes seven commands. The native dialog plugin separately provides access to the platform folder picker.

| Alpha command | Contract |
|---|---|
| `list_downloads()` | Return the current queue snapshot with status, progress and segment summaries. |
| `add_download(request)` | Accept `url`, `directory`, optionally `fileName` and `connections`, and return the accepted download. |
| `pause_download(id)` | Ask the engine to pause the selected transfer. |
| `resume_download(id)` | Ask the engine to resume the selected transfer. |
| `cancel_download(id)` | Cancel the selected transfer. |
| `default_download_directory()` | Resolve the platform Downloads folder. |
| `show_download(id)` | Ask the platform file manager to reveal a completed file that still exists. |

The Rust state enum serializes as `queued`, `preparing`, `downloading`, `pausing`, `paused`, `finalizing`, `completed`, `failed` and `canceled`. The current contract returns human-readable command errors. The history store uses a locked, versioned `queue.json` published through a synced temporary file. SQLite, adaptive policy, packaged update automation and the proposed event contract are later work. Alpha state contains full source URLs, so use public test links until sensitive URL redaction and secure persistence land. The static design preview and browser development mode use simulated downloads.

### Android alpha

The ARM64 APK uses the same engine and queue as desktop. The Android window provides native safe areas and keyboard insets. A dedicated Svelte shell puts Downloads, Add URL, and Settings in a bottom dock. Android keeps active work in a Kotlin foreground service, writes completed files in app-private storage, and exports a copy through the Storage Access Framework when the user chooses Save copy. Android publishes an intact staging file atomically without clobbering an existing destination. A durable journal allows restart recovery between the rename and the final queue update.

Run from the repository with Rust, Node.js, pnpm, and [Tauri platform prerequisites](https://v2.tauri.app/start/prerequisites/):

```sh
pnpm install --frozen-lockfile
pnpm tauri dev
```

Use `pnpm dev` for the browser UI and mock transport. `cargo test -p bododownload-engine`, `pnpm check`, and `pnpm build` check the current engine and frontend. `pnpm tauri build` builds the platform bundle. Signed production distribution, Linux packaging, and production performance targets require additional verification.

### Local verification

On Apple Silicon macOS, the debug application bundle loaded its embedded UI. A real 48 MiB transfer used four simultaneous HTTP requests. The native folder picker selected a test destination. The app paused at 22 MiB with no final file, was quit and relaunched, recovered the checkpoint, resumed, and displayed 100% completion. The fixture’s SHA-256 matched the finished file and Finder selected it. Four Rust integration tests cover parallel data and duplicate names, pause and resume across a reopened queue, a changed validator, and sequential fallback.

| Capped HTTP/1.1 fixture | One request | Four parallel ranges | Rust peak RSS, one / four |
| --- | ---: | ---: | ---: |
| 32 MiB, 8 MiB/s per request | 7.84 MiB/s | 28.79 MiB/s | 5.6 / 8.0 MiB |
| 64 MiB, 16 MiB/s per request | 15.71 MiB/s | 57.97 MiB/s | 5.7 / 8.1 MiB |

Both fixtures verified SHA-256 and observed four overlapping range requests. These are isolated loopback samples, captured in an optimized headless Rust process. RSS excludes the webview. The fixtures confirmed parallel requests and similar peak memory at both file sizes. Real WAN, sustained high-bandwidth disk I/O, and cross-OS performance are release gates.

Reproduce the default fixture after building the transfer probe:

```sh
cargo build --locked -p bododownload-engine --release --example transfer_probe
python3 scripts/bench-loopback.py target/release/examples/transfer_probe
```


The competitive check uses an optimized BodoDownload probe and the official Mister Download Manager v0.5.2 Apple Silicon CLI. The shared fixture times file publication and verifies the output hash afterward. The current engine gathers up to 1 MiB of input per active request and syncs the whole staging file before persisting an aggregate checkpoint. It saves progress every four seconds, at pause, and before final publication. [Competitive benchmark](performance.md)

## The Rust engine owns file bytes and recovery

```mermaid
flowchart LR
    UI["Svelte view and Bits UI"] --> Host["Tauri command host"]
    Host --> Service["Rust queue and scheduler"]
    Service --> HTTP["HTTP transport pool"]
    Service --> Storage["Staging file and finalizer"]
    Service --> Journal["Durable task journal"]
    HTTP --> Origin["User-selected source"]
    Service -->|"Coalesced snapshots and events"| Host
    Mobile["Swift or Kotlin lifecycle adapter"] --> Service
```

The Rust workspace keeps engine logic in `crates/engine`, the native bridge and window lifecycle in `src-tauri`, and the view in `src`. Feature growth can split the engine into `model`, `http`, `schedule`, `storage` and `journal` modules within the crate. A second binary or crate earns its place when its privilege boundary or release cadence requires it. Tokio owns asynchronous network and scheduling work. A long-lived reqwest client reuses connection pools. A bounded writer performs positioned file operations and checkpoint syncs outside async worker threads. Blocking work uses an explicit bounded worker budget because Tokio’s default blocking pool is intentionally large. Desktop background presentation is a product setting planned for later. A full quit should checkpoint and stop tasks. A separate background process is a later decision. [reqwest client pooling](https://docs.rs/reqwest/latest/reqwest/struct.Client.html), [Tokio blocking work](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html)

### HTTP correctness and multi-connection policy

| Response or condition | Required behavior |
|---|---|
| Initial request | Probe with a bounded `GET Range: bytes=0-0` and `Accept-Encoding: identity`. A HEAD request can provide display hints but never proves bytes can be assembled. Reuse the probe byte only after validation and durable write. If `200` is a normal full-body response, stream that response directly when possible. |
| Valid `206` | Require a single `Content-Range` with expected start/end and a stable known total. Verify the body length and identity coding. Plan disjoint half-open extents internally and convert to HTTP’s inclusive end with checked 64-bit arithmetic. Use the original representation’s strong ETag in `If-Range` on each subsequent extent. A missing response ETag on conditional `206` may be legal. If it is present and mismatches, invalidate the generation. |
| `200` on a resumed or segmented request | Never append it at a nonzero offset. Stop the generation, settle its writers, re-probe, and start a new full-body transfer or ask for restart if that would discard meaningful committed bytes. |
| `416` | Validate any returned total against the original, reconcile only with a valid durable coverage map, and otherwise re-probe. `416` alone never proves completion. |
| No strong ETag or unknown total | Use one streaming request. Show indeterminate progress for unknown totals. Conservative first release restarts after interruption without a validated representation. Servers that send a weak ETag can still serve successful single-stream downloads. For HTTP/1.1 bodies framed only by connection close, report unverified length unless an independent digest verifies the output. |
| Encoded response | Keep the ranged path identity-only with automatic decoding disabled. Full-stream handling can support decoding as a separate path with distinct accounting. Never join encoded byte ranges with decoded output. |
| Redirect | Limit hops, detect loops, forbid URL schemes outside HTTP(S) and block authenticated HTTPS-to-HTTP downgrade. Strip app-issued auth/cookies on origin change and validate the new origin policy before the follow. A changed terminal resource needs explicit match under our resume policy. |
| `429`, `503`, intermittent I/O | Honor `Retry-After` per origin, including HTTP-date. Use jittered, bounded retry for other retryable failures. Offer “Update link” on expired or signed-URL failures. Keep the old checkpoint until the replacement representation proves it matches or the user confirms restart. |
| Repeated validator validation failure | Pause and explain “The file changed on the server.” No combination of bytes from different generations reaches completion. |

Transfers should expose **streams** to the user because multiple HTTP/2 requests can share one connection. Starting defaults for desktop beta are three active jobs, two initially parallel eligible streams per large job, a normal per-job cap of eight, eight streams per origin, and a global cap of 24 requests. A segmented job can exceed its initial count only when speed measurably improves over stable windows and the remaining work justifies extra requests. Start with a 10–15% gain threshold in 4–8-second windows and target 8–64 MiB disjoint extents based on remaining work and recent rate. Lease ranges lazily and split only unleased tails. Use a fair per-origin queue and reserve capacity for small jobs. Reduce the target on low disk throughput, retry pressure or little gain. Specialist benchmark profiles may raise the caps for controlled servers. Keep the production defaults conservative, honor server backoff, and distinguish requested streams from actual TCP connections in diagnostics. Deferring a split on low headroom is preferable to keeping one worker alive for a long final extent. Exact probe thresholds, chunk sizing and cap values are tuning inputs for benchmarks, rather than product promises. [RFC 9110 range requests](https://www.rfc-editor.org/rfc/rfc9110.html#section-14), [RFC 9110 conditional requests](https://www.rfc-editor.org/rfc/rfc9110.html#section-13), [RFC 9110 Retry-After](https://www.rfc-editor.org/rfc/rfc9110.html#section-10.2.3), [RFC 9112 message framing](https://www.rfc-editor.org/rfc/rfc9112.html#section-6.3)

The engine starts with equal validated extents and a fixed cap. It can reopen a clear slow outlier once from its acknowledged offset. After at least half the workers finish, it can settle the remaining writes and reassign the unused slots across substantial unfinished ranges within the original cap. Adaptive initial stream counts, shared rate limits, broader fairness and HTTP/3 remain tuning work. A global token bucket bounds requested-rate policy and per-origin budgets prevent a large job from dominating. Send status and byte deltas to the UI at a maximum of four updates per second when visible. Send terminal transitions immediately, drop intermediate progress while the app is hidden, and reconcile on reattach. Use a wall-clock size-weighted moving average for display speed. Keep total and committed byte counts authoritative in Rust. [Tauri ordered channels](https://v2.tauri.app/develop/calling-frontend/#channels)

`replace_download_link` takes `{ id, url }` for a paused or failed local download with saved ranges. The command verifies the fresh link before updating the existing record and queuing its resume. A matching final URL, strong ETag, and length reuses the saved ranges immediately. If the final URL differs, the engine checks the saved ranges byte for byte against the new resource before fetching the remainder. The saved data stays in the original partial file throughout verification. A changed validator or a full response to a conditional range request leaves the verified progress in the queue. [RFC 9110 validator scope](https://www.rfc-editor.org/rfc/rfc9110.html#section-8.8.1)

### Filesystem and durable metadata

Each job owns an app-generated, open-exclusively staging file in its destination volume. No concatenation step or second complete file is needed for normal desktop finalization. The engine writes referenced extents at explicit offsets, handles short writes, bounds metadata parsers and tracks an explicit durable high-water offset in every extent. A sparse or preallocated file length says nothing about written coverage. On supported volumes, check disk space before large transfers and surface `ENOSPC` as an actionable pause. Reservation/preallocation is conditional on volume support and policy, with metadata stored in the app's local data directory. Align the staging and publish operation to a tested same-volume `no-clobber` primitive. Sanitize download names and handle Windows reserved names, control characters, path separators, Unicode display and collision suffixes. Resolve and open within the selected directory while guarding against symlinks and reparse-point swaps. Retain OS provenance and quarantine metadata as appropriate and open files only when the user asks. The filename fallback is `Content-Disposition`, URL basename, then a generated safe name. [RFC 6266 filename handling](https://www.rfc-editor.org/rfc/rfc6266.html#section-4.3)

For production, use a local SQLite WAL journal with migrations and a dedicated single logical writer. Persist task ID, generation, safe display name, source reference, destination bookmark/path, validator, intended identity, expected size/digest, state, timestamps and user policy. Store each extent's start, end and durable high-water offset under its task/generation key. Store reusable credentials or sensitive signed URLs separately in an OS-backed secret store if persistence is needed. The journal can reference a credential ID and present a redacted origin. A lost secret yields “Link expired” or “Sign in again.” Store only bounded structured events for recovery and diagnostics. Keep file I/O outside SQLite. Snapshot settings belong in the same migration/recovery plan. SQLite WAL requires compatible local filesystem semantics. FULL synchronous durability is the starting point for checkpoints. Tune frequency using measured disk economics. [SQLite WAL](https://sqlite.org/wal.html), [SQLite synchronous mode](https://www.sqlite.org/pragma.html#pragma_synchronous)

The crash protocol is **write → sync → commit**, so a journal entry can never mark an unsynced interval complete. Snapshot written offsets, flush the staging data, then advance only those durable offsets in one transaction after confirming the job generation. Start with a checkpoint every five seconds or 256 MiB per job, whichever comes first, plus before pause and finalization. Use a ceiling on unsynced bytes if advertising a maximum recovery cost. A crash before commit may lead to some overwritten identical bytes after revalidation. A pause stops scheduling and waits for worker acknowledgement, drains the bounded writer, syncs and commits before showing “Paused.” Cancel and restart wait for the old generation to stop writing before clearing or reusing any staging state. Verification compares the required digest when the user supplied one, verifies exact byte coverage and then journals a `Finalizing` record containing file identity and intended destination. Publish atomically on the same supported filesystem and make directory metadata durable where supported. On restart, reconcile every `Finalizing` record against staging and final identities before marking completed. Ambiguous identity or incomplete range coverage is an error state with recovery actions. Cross-volume exports and mobile provider publishes use a separate staged copy, verify it and surface “Saving” until the operation succeeds. Distinguish “Complete” from “SHA-256 matched” in the UI. A source-generated message digest for one range is not a whole-file digest. [HTTP digest field semantics](https://www.rfc-editor.org/rfc/rfc9530.html)

### Queue states and command contract

| User-visible state | Engine transition or action |
|---|---|
| Queued | Accepted task waits for a transfer slot. It can be paused or canceled. |
| Checking link | Probe result is being validated. A fast cancel removes queued network work. |
| Downloading | Speed and ETA display only when meaningful. Show percent from expected bytes where known and distinguish bytes received from recovery-safe progress in diagnostics. |
| Pausing / Paused | Pause drains writes and saves the last safe checkpoint. User resumes or cancels. |
| Waiting / Retrying | Reason and retry time are visible. Reasons include network, metered setting, request backoff, OS scheduling and unavailable destination. |
| Verifying / Saving | Network activity may be zero. Verify and publish each complete once, or resolve to recoverable action. |
| Complete | Completed file can be opened or revealed, and the record can be removed without deleting the file. |
| Needs attention | Error code maps to an action such as Retry, Update link, Choose folder, or Restart download. |
| Canceled | Closed generation cannot publish. Remove the durable record independently of deleting a partial or complete file. |

Version the control contract from the Rust host to the UI. Commands need a durable task identifier, idempotency for retriable mutations and predictable domain errors. Prefer `list_downloads(cursor, status, query)`, `add_download(request)`, `download_detail(id)`, `pause_download`, `resume_download`, `cancel_download`, `retry_download`, `set_priority`, `update_link`, `reveal_download`, `get_settings` and `set_settings` as the production surface. A cursor page includes stable sort keys and bounded summaries. A progress subscription emits the monotonic event sequence, task generation, observed/committed bytes, optional total, speed, active streams and state/change reason. When a gap or generation change occurs, request a fresh snapshot. Keep raw `u64` byte counts exact over IPC using decimal strings when the numeric value can exceed JavaScript's safe integer range. Never send payload bytes, trusted credentials, arbitrary OS paths for generic commands, or a full list each tick. The commands above describe the transfer contract. Android also reports its runtime and exports completed files through the system picker. Paged snapshots, ordered progress events and structured errors are the target.

## One interface across platforms, with native behavior where it matters

| UI choice | Why it fits | What would change the decision |
|---|---|---|
| **Tauri 2 + Svelte 5 + Bits UI** | Rust keeps the engine and app boundary in one toolchain. Familiar HTML controls and Bits UI's headless focus, menu and dialog primitives support an original visual system. System-provided WebViews avoid bundling a browser engine. | A blocking accessibility, smoothness or memory problem across WebView2, WKWebView or WebKitGTK that remains after profiling a representative queue. [WebView matrix](https://v2.tauri.app/reference/webview-versions/), [Bits UI documentation](https://bits-ui.com/docs/introduction) |
| Flutter + Rust bridge | A strong alternative when a single rendering engine and mobile UI coverage outweigh desktop shell simplicity. Flutter covers the five target systems, and the bridge supports asynchronous Dart/Rust calls. | Compare against the same Mac, Windows and Linux fixtures. Measure startup and process-tree footprint with Rust engine linked. Factor in extra runtime, Dart and generated binding maintenance. [Flutter platforms](https://docs.flutter.dev/reference/supported-platforms), [Flutter architecture](https://docs.flutter.dev/resources/architectural-overview), [Rust bridge](https://cjycode.com/flutter_rust_bridge/) |
| Slint + Rust | An all-Rust-first alternative with `.slint` UI, desktop and documented mobile targets. | Evaluate screen readers, keyboard navigation, accessible queue/table behavior, native services and real distribution. For proprietary builds choose an appropriate license and plan its attribution or paid terms. [Slint docs](https://docs.slint.dev/latest/docs/slint/guide/getting-started/), [license terms](https://slint.dev/terms-and-conditions) |

Product consistency comes from shared status vocabulary, spacing, color roles, typography, action hierarchy and recovery patterns. Keep native window controls, file pickers, notification permission, accessibility scaling and platform shortcuts. Bundle assets locally. Use a single theme contract with System, Light and Dark settings, a strong focus ring, visible status labels and an optional compact density. Use one UI typeface with tabular numerals for file size, time and speed. The primary accent points to Add download, selected items and active progress. Success, warnings and errors pair color with text and icons. Speed and stream charts are secondary to the task list and have accessible summaries. A finished file remains understandable with reduced motion or forced colors.

| Surface | Main question | Behavior and acceptance |
|---|---|---|
| Queue | What is transferring, and what needs me? | Show name, origin, status, progress, rate and ETA with stable rows. Active, Completed and Needs attention narrow the view. Search selects a bounded page. Use accessible pagination alongside viewport rendering if assistive technologies need it. |
| Add | What will download, and where? | A visible Add button and explicit Paste shortcut. Validate HTTP(S) syntax locally, accept first-party native destination selection, warn about duplicates, offer a filename and open details only when needed. Transfer starts after the visible confirmation action. |
| Inspector | Why is this task behaving this way? | Show the current lifecycle, connection/range detail, destination and useful recovery action. Optional transfer-rate history has a text summary. Desktop uses a side pane. Compact layout turns it into a screen or sheet. |
| Completed | Where is the result? | Open and Show in folder are distinct actions. Missing/moved files offer Locate. Remove record and Delete file remain distinct. |
| Settings | How should this app run? | Separate appearance, downloads, network and privacy groups. Show selected folder, active task limit, safe bandwidth policy and notifications. Verify native dialogs, help text, focus return and validation. |
| Empty / error / blocked | What is the next action? | Use clear plain-language reasons. Example “Can’t save to this folder. Choose another folder.” Retry controls preserve an existing partial unless the user selects restart or deletion. |

Desktop supports keyboard-only use, gainable search focus, arrow navigation, distinct multi-select and command-key differences. The mobile layout keeps Add and queue filters within reach and moves secondary actions into menus or details. Support 320 px reflow, 200% text/zoom where supported, screen-reader labels, a minimum 4.5:1 contrast for normal text, reduced motion and appropriately large touch targets. Never announce every progress tick to a screen reader. Announce meaningful task state transitions politely. Test collation/numeric formatting, long translated strings, emoji and RTL filenames with isolation in the list. Menus and dialogs should return focus to their trigger. [WCAG 2.2](https://www.w3.org/TR/WCAG22/)

### Mobile execution follows the operating system

| Platform | Proposed execution and storage | Device gate |
|---|---|---|
| Android | Android 14/API 34+ beta. Kotlin `JobService` uses a user-initiated data-transfer job and a notification, with bounded Rust work. Its lifecycle starts without a WebView. Persist checkpoints even when Android omits `onStopJob()`. Stage privately, then publish to Downloads or a user-selected Storage Access Framework document. Show waiting for Wi-Fi and stop/resume states. | Start while visible, lock the device, change Wi-Fi, simulate restrictions, stop from Android Task Manager, restart from notification/app, export to a scoped destination and verify digest. Validate 16 KiB page ABI on supported hardware. |
| iOS and iPadOS | Future background work would use Swift background `URLSession`, one stable session and one OS-managed background request per file for beta, with persisted task ID mapping and optional opaque resume data. Move the temporary result before returning from the completion callback and hand finished file verification to Rust. Export through Files/document picker. State clearly that the OS controls timing and background capabilities. | Signed real device and supported app delegate glue. Verify callback with UI/WebView absent and with system termination. Distinguish user force-quit, which cancels active background transfers. Test resumption, locked device, low storage, iCloud Files export and automatic redirect policy. |

Tauri documents Kotlin and Swift plugins. Its published template does not establish the required iOS background `UIApplicationDelegate` callback path. Treat that as an implementation spike. If stable host integration cannot be proven, use a thin native iOS host over the shared Rust model and keep the same design tokens and flows. Apple’s background session follows redirects automatically, which requires an explicit eligibility policy for background handoff. Keep broadly sensitive auth, unsafe redirect or strict custom transport modes on a transport that can enforce the configured policy. The upper layers should negotiate capabilities instead of showing controls that mobile cannot honor. [Tauri native plugins](https://v2.tauri.app/develop/plugins/develop-mobile/), [Android user-initiated transfer](https://developer.android.com/develop/background-work/background-tasks/uidt), [Android document access](https://developer.android.com/training/data-storage/shared/documents-files), [Apple background downloads](https://developer.apple.com/documentation/foundation/downloading-files-in-the-background), [Apple background session configuration](https://developer.apple.com/documentation/foundation/urlsessionconfiguration/background(withidentifier:)), [Apple document picker](https://developer.apple.com/documentation/uikit/uidocumentpickerviewcontroller)

## Security boundaries and operational decisions

- Bundle trusted interface code without a remote WebView, use a strict content security policy, and allow only the native commands and plugins each window needs. Treat every remote filename, URL, header, integrity value, extension input and cached record as untrusted. Render strings as text. Own URL policy, path reservation and resource accounting in Rust so every client shares the checks. Keep OS file-open and reveal commands scoped to task identities. [Tauri capabilities](https://v2.tauri.app/security/capabilities/)
- Default to HTTPS and validate TLS. When a user explicitly adds a plain HTTP URL, explain that data is unencrypted before continuing where the platform permits. Do not silently follow a secure URL to HTTP. Explicit local/private-network URLs can be legitimate for a local file manager. Relayed URLs from browser handoff and unexpected public-to-private redirects require an explicit product policy and review. Strip credentials on origin changes and never persist raw authorization headers in the transfer journal or diagnostics.
- Keep redacted local logs and a previewable support bundle. Record error codes, platform/build, phase, durations and byte counts. Exclude query strings, secrets, local destination paths and file content by default. Keep history removal separate from completed file deletion. User-controlled cleanup covers old app-owned partials and reports. No active partial should be touched by cleanup.

## Performance and failure tests decide when to ship

Numbers below are **proposed gates**, not measured product performance. Record the CPU, storage throughput, network RTT, sustained goodput, OS and WebView version with each run. Use the same files, profile and TLS policy across baselines. Separate network-only estimates from verified file publication time. A warm cache and a one-file LAN test measure different things than a cold multi-job queue.

| Area | Proposed gate and reproducible fixture |
|---|---|
| Memory | Payload budget starts at 16 MiB. Example sizing uses one 256 KiB owned slab at each of 24 active requests (6 MiB) plus a 16-slab writer queue (4 MiB), with headroom for staging and verification. Make a 32 MiB ceiling a separate tuning option on high-bandwidth systems. A bounded message count alone cannot enforce the payload budget. reqwest/TLS/HTTP buffers, UI subprocesses, SQLite and OS file cache are measured separately. Run 10 GiB and 50 GiB streamed downloads with the same request cap. Peak private memory should remain independent of file size within noise. Track engine memory and child processes independently. |
| Idle/headless | Proposed p95 idle desktop process-tree private resident memory ≤ 150 MiB on reference configurations after 30 s, open queue CPU ≤ 1% over a 60 s sample. Calibrate once across OS accounting differences. Engine-only figures get their own baseline. |
| Throughput | On a controlled 1 GbE fixture with SSD headroom, use p50 of five runs and aim for ≥ 90% of the same-configuration direct `curl` goodput on a non-throttled source. On an origin limited per HTTP/1.1 connection and stable ETag, aim for ≥ 3× the one-connection baseline with four actual connections. Verify via server socket logs. Run `aria2c` as a side-by-side benchmark with explicit options and server capacity. Test high RTT and server-wide limiting separately. An 8 Gb/s path at 40 ms has a bandwidth-delay product around 40 MB, so measure transport windows on a fast lane instead of raising the application payload budget blindly. |
| UI responsiveness | 10,000 history rows and 24 active requests, no repeated rendering of the whole queue, p95 common interaction ≤ 100 ms, bounded DOM and no growth from hidden-window progress. Native shell stall, close/reopen and screen-reader checks on each packaged target. |
| Integrity | Same digest for single stream and segmented requests. Cover bad/overlapping `Content-Range`, truncated body, representation flips, unknown total, range-ignorant server, redirect loops, 401/403/429/503, cancellation, filename collisions, symlink/reparse races and large offsets. |
| Crash consistency | Kill the app at each durable boundary. Inject loss before/after file sync, DB commit, publish and final journal commit. Test OS restart, disk full, unplugged volume and old schema. No falsely complete file, no silent overwrite, and no surviving valid writer after a replacement generation. |
| Mobile | Real-device Wi-Fi/cellular transitions, long screen-off transfers, thermal or job stop, suspended process, system termination, force-quit, large file export, storage space and provider conflict. Confirm UI capability availability reflects the backend. |

Use an in-process scripted HTTP server for protocol and fault tests. Add a controlled network profile for loss/latency and sparse reusable fixture generation where semantics permit. Data writers should have a test mode that injects short writes and sync errors. CI covers domain and E2E HTTP fixtures before packaging. Run browser-based view tests with mock command results and packaged smoke tests on each actual runtime. Native assistive technologies, dialogs and mobile lifecycles need their own pass. Delete generated large benchmark and build artifacts after the run. Store only the small result summaries needed to evaluate regression.

### Distribution and updates

Start with direct desktop beta packages. Windows 11 x64 uses a timestamped Authenticode-signed per-user NSIS installer with WebView2. macOS Apple Silicon uses a Developer ID Application signed, notarized, stapled DMG. Linux starts with an Ubuntu LTS `.deb` on a documented WebKitGTK and glibc baseline. Add Intel Mac, Windows Arm and other Linux distributions and packages when the install, upgrade and accessibility matrix is green. Store channels, Android (AAB and internal testing) and iOS (TestFlight and App Store) follow device and signing gates. App stores own store-distributed updates. [Tauri distribution](https://v2.tauri.app/distribute/), [macOS signing](https://v2.tauri.app/distribute/sign/macos/), [Windows signing](https://v2.tauri.app/distribute/sign/windows/), [Apple review guidelines](https://developer.apple.com/app-store/review/guidelines/)

Use GitHub Actions for PR checks and native matrix builds where runners are available. Use the existing Montana CI organization onboarding path only if dedicated runners are needed and provisioned through the existing CI repo. Keep signing credentials outside PR jobs. Build from locked dependencies, pin toolchains, sign and notarize in a protected release workflow, and exercise clean install, upgrade, uninstall and update rollback recovery. Host published versioned artifacts in Cloudflare R2 with a separate release retention policy. Release notes, checksums and source/build provenance ship with the artifacts. Promote a signed manifest only after artifacts are available. For supported direct packages, Tauri verifies update signatures with a bundled public key. Keep a protected recovery backup of the signing key, test rejection of a tampered installer, and defer restart/install while transfers are active. Package-managed variants honor their channel. A migration should be additive or have a tested recovery path before auto-update is enabled. [Tauri updater](https://v2.tauri.app/plugin/updater/#signing-updates)

### Implementation order

1. Keep the initial Rust engine and app shell narrow enough to complete a verified local download from the normal UI. Test direct HTTP on a local fixture, disjoint ranges, cancellation, pause and error mapping.
2. Add the persistent journal and staging finalizer together. Implement schema migration and crash reconciliation with failpoints before polishing the restart UX.
3. Add adaptive scheduling, prioritized fairness, rate limits and tuning telemetry through a reproducible performance harness. Ship caps measured on hardware and revise tuning only with evidence.
4. Finish desktop OS integration, queue UX, accessibility and its package matrix. Sign beta artifacts and test updates against a copied real database before rollout.
5. Build Android and iOS transfer lifecycle spikes independently. Promote a mobile feature only after the OS adapter can honor its guarantee.

The key implementation sequencing decision is to delay aggressive concurrency and release marketing until **a verified file is correct after interruption**. Once the data and state contracts are durable, desktop and mobile can make different transport choices and still present a consistent, trustworthy queue.

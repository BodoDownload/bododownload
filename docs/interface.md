# BodoDownload interface design

BodoDownload is a local transfer queue for people who regularly pull large files, manage unreliable links, or need to download several files at once. The interface should answer three questions at a glance. What is downloading? When will it finish? What action can I take if it stops?

The desktop app targets macOS, Windows, and Linux. Android uses a dedicated phone layout. The transfer states and commands are shared, with platform-specific navigation and file pickers. iOS remains a future target.

## Product scope

The IDM workflow reference is its single main list, a prominent way to add a URL, and visible pause and resume controls. BodoDownload brings inspection into the same window. The default screen stays focused on the current transfer, without a toolbar full of commands and categories. ByBodo’s other products informed the shared-components approach, consistent behavior across platforms, and short copy. BodoDownload has its own visual identity. [IDM main dialog](https://www.internetdownloadmanager.com/support/using_idm/using_idm.html)

## Visual system

| Role | Direction |
| --- | --- |
| Application shell | Cool gray navigation `#EDF0F5`, work surface `#F8F9FC`, white inspectors and dialogs |
| Text | Ink `#172038`, secondary copy in a darker slate, subdued detail kept readable against each surface |
| Action and selection | Cobalt `#244FE8` for the primary action, selected navigation, progress, and keyboard focus. Selection also has a background or line treatment. |
| Transfer states | Green for completed, amber for paused or waiting, red for failed. Every state has a text label. Plain gray represents inactivity. |
| Typography | System UI text with 13–14 px desktop body and controls, 22–26 px section title, tabular figures for bytes, rates, and estimates |
| Spacing | Four-pixel spacing grid, 16–24 px page gutters, 56–68 px regular queue rows, 48 px touch targets on the phone |
| Shapes | 8–12 px control radii, quiet dividers, visible focus ring with an offset, full border on popovers |
| Motion | Short, interruptible disclosure and selection feedback. Progress movement comes from transfer updates. Reduced-motion preferences disable nonessential movement. |

The prototype opens in light mode. The desktop app follows the system by default and offers both light and dark tokens with equivalent status and focus roles. System fonts, bundled icon assets, and no network-loaded visuals keep launch independent of a connection.

## Main window

- **Navigation** holds Downloads and Settings. The download list owns its status filters, search, and counts.
- **Queue** puts filename and state first. With room, it adds written and total bytes, speed, and estimated remaining time. The action follows the state. Pause and Resume stay visible for frequent use. Retry is visible for failures.
- **Inspector** follows the selected row and preserves selection when new progress arrives. Show source host, destination, byte totals, active request count, and byte coverage. On wider windows it sits to the right. At narrow widths it opens from the selected row and returns focus to that row when closed.
- **Activity strip** reports aggregate live throughput and the number of active transfers. A short throughput trend can help explain stalls. Hide it in a fresh queue until it has useful data.
- **Layout** anchors the queue between an approximately 210 px rail and 336 px inspector on wide windows. Collapse the inspector first, then compress the rail. A narrow desktop window can use the single-column layout and full-screen transfer details.

## Android phone

- **Dock** puts Downloads, Add URL, and Settings within reach at the bottom of the screen. It follows the inset BodoBazi navigation pattern and the labeled touch targets used by BodoVPN. The current screen has a selected treatment. The middle Add URL action opens a full-screen form.
- **Downloads** opens on a single-column list. Each row shows its filename, transfer state, amount, and progress when the total is known. Pause, Resume, Retry, or Save copy sits beside the filename. Tapping anywhere on the row's main area opens full-screen details. Search is available from the header.
- **New download** starts with the URL and optional filename. The connection limit is collapsed by default. The form scrolls when the keyboard opens, with Start download remaining reachable. Returning to Downloads restores access to the dock.
- **File storage** starts in the app's private area. When a transfer completes, Save copy opens Android's system location picker. The completed transfer stays available if the user closes the picker.
- **Settings** uses the same appearance and connection options as desktop, with phone-sized fields and controls. The interface respects the system's safe areas and reduced-motion preference.

## Flows

### Add a download

On desktop, open **Add URL** from the toolbar or press **N**. On Android, use **Add URL** in the dock. Paste one URL and optionally set a filename. Desktop initializes the destination from the OS Downloads directory and offers a native folder picker. Use a bounded connection choice as an advanced option. Let the user submit as soon as the input is valid. Resolve server range support in the new row's **Preparing** state.

If the location is not writable, preserve the URL and entered filename and focus the destination field. If the final filename is already in use, offer to keep both or choose a new name. The default behavior preserves the existing file. A missing filename or unknown length still allows an ordinary download when a safe name can be inferred or provided.

### Manage a transfer

| State | Row and inspector behavior |
| --- | --- |
| Queued | Show the reason when known. Offer Pause or Cancel. Place manually queued items in their scheduled order. |
| Preparing | Show indeterminate progress and Cancel while checking the response. |
| Downloading | Show written bytes, total when available, live rate, ETA only with known length and enough samples, and Pause. |
| Retrying or waiting | Show why and the next attempt time when available. A user can pause or cancel pending work. |
| Paused | Freeze meaningful progress, clear ETA, and show Resume. Explain when the server requires a restart from zero. |
| Verifying or finalizing | Display the actual phase. Keep the final file action disabled until the durable completion event. |
| Completed | Show final byte count and Reveal in folder. Keep **Copy source URL** separate and deliberate. |
| Failed | Show a plain-language cause and one recovery action. Examples include **Choose a different folder**, **Retry**, and **Replace expired link**. |
| Canceled | Retain a history record. **Download again** creates a new item if supported. |

Canceling live work and discarding its partial data is a deliberate action. Clearing a history row is separate from deleting its output file. Downloaded executables never open automatically. Long file names can be read in full in transfer details.

### Read byte coverage

The byte map is a left-to-right address space. Cobalt means bytes were written, a lighter mark indicates work in flight when that signal is available, and a neutral track represents remaining bytes. Each range uses exact relative byte offsets. The coverage map answers which bytes are present. The active request count answers how much parallel work is happening. For assistive technologies, expose a short progress summary and a textual list of segments when expanded.

A full-coverage state alone does not mean completion. Verification and publication can still fail and remain visible phases. Speed reflects recent committed writes and returns to zero when paused or complete. If total size is unknown, use transferred bytes and rate without a percentage, byte map, or ETA.

### Recover

Use concise instructions beside the failed item and preserve that item in the queue. **Server doesn't support resuming. Resume starts from the beginning.** explains a fallback before it costs time. **The file changed on the server. Restart download.** explains why old ranges cannot be reused. **The destination is full. Free space or choose a different folder.** gives a concrete next action. Diagnostics can show transport and HTTP error codes while redacting authorization, cookies, and signed URL query strings.

### Configure

Keep settings to appearance and the default request limit in the alpha. The OS Downloads folder is the starting destination. The engine starts with a request cap of eight and uses fewer when the file or server requires it. Manual overrides sit under Advanced in the Add URL dialog. A global rate limit can be evaluated if users routinely need to share a link. The demonstration identifies simulated controls.

## Platform behavior and accessibility

- Keyboard focus follows the workflow. After an add dialog closes, focus returns to the New download button or the new row. Tab moves through interactive controls. Escape closes the topmost modal or compact inspector. Navigation and state changes are usable without a pointer.
- Queue and dialog controls have explicit names. Updates announce state changes and errors, not every chunk or speed sample. Validate VoiceOver, Narrator, and Orca on the chosen webviews. Text and functional controls need AA contrast and must reflow at 200% zoom.
- Desktop can retain the visible window while transferring. A regular window is sufficient for the first release. A later background option needs a clear way to see and stop active transfers.
- Android shows a transfer notification during active work and provides a system picker for exporting completed files. The phone list and details can scroll independently of the dock. The native window reserves room for Android’s status bar, navigation controls, and keyboard.
- Prepare English and Persian strings before desktop beta and preserve the same action order and labels across platforms. Format rates and sizes with a consistent unit convention, timestamps in the user's locale, and plural forms for connections and transfers. Test longer labels and right-to-left reading before shipping localized builds.

## Acceptance examples

| Scenario | Expected result |
| --- | --- |
| First launch with no history | A clear empty state with New download |
| Two downloads in progress | Aggregate rate, independent rows, meaningful focus and selection |
| Unknown total size | Show downloaded bytes and rate without a progress percentage or ETA. |
| Offline, suspended, or rate limited | Explain the reason and any scheduled retry. Keep Pause available. |
| File move or export fails | Do not show Completed before the final file is published. Preserve a recoverable state. |
| Long names and small windows | No clipped primary action. Filename, state, and pause remain reachable. |
| Keyboard or screen reader only | Add, inspect, pause, resume, reveal, and recover from a failure without mouse input. |
| Android keyboard is open | The URL field and the Start download action stay reachable. Back dismisses the keyboard first. |
| Android gesture or three-button navigation | The dock stays tappable above the system navigation area. |
| Android Save copy | Android opens its location picker. Canceling the picker keeps the completed transfer available. |

[WCAG 2.2](https://www.w3.org/TR/WCAG22/), [Tauri webview versions](https://v2.tauri.app/reference/webview-versions/).

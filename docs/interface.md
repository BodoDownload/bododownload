# BodoDownload interface design

BodoDownload is a local transfer queue for people who regularly pull large files, manage unreliable links, or need to download several files at once. The interface should answer three questions at a glance. What is downloading? When will it finish? What action can I take if it stops?

The desktop app targets macOS, Windows and Linux. Android and iOS use the phone layout on narrow screens. The gesture for opening files follows the platform even when the window changes width.

## Product scope

The IDM workflow reference is its single main list, a prominent way to add a URL, and visible pause and resume controls. BodoDownload brings inspection into the same window. The default screen stays focused on the current transfer, without a toolbar full of commands and categories. ByBodo’s other products informed the shared-components approach, consistent behavior across platforms, and short copy. BodoDownload has its own visual identity. [IDM main dialog](https://www.internetdownloadmanager.com/support/using_idm/using_idm.html)

## Visual system

The full spec lives in [design/README.md](../design/README.md), with shared tokens and the 19 themes in [design/tokens.json](../design/tokens.json). Installed screens in `crates/slint-app/ui` consume the [native Flow library](../design/flow/index.slint) through `@flow`. The browser preview uses `src/lib/ui` and has a gallery at `/gallery.html` in `pnpm dev`.

| Role | Direction |
| --- | --- |
| Theme | Lime (cream `#F3F1EA`, ink `#111110`, lime `#C6F36C`) by day, Lime Night after dark. Auto follows the system. The Theme sheet shows all 19 colour, gradient, and monochrome swatches. |
| File kinds | Each kind (video, disk image, document, audio, archive, data, image, installer) has a colour and a Tabler icon. Rows fill in that colour as bytes arrive. |
| Transfer states | Paused and failed rows use a striped fill. Failed rows tint red and show the cause. Every state also has words or an icon label. |
| Typography | Geist for text, Geist Mono for figures, bundled with the app. Tabular figures for bytes, rates, and estimates. |
| Icons | Tabler, bundled. Icons over text; every icon button has a name and a tooltip. |
| Brand | The same pixel octopus sits beside the time left and appears on browser offers. Its tile and both goggle highlights follow the theme together. The installed icon stays lime. |
| Motion | Rows glide between sections (280 ms ease-in-out). Sheets and drawers enter on the drawer curve and ease in and out on dismissal. Toasts slide from the bottom. Reduced motion keeps fades only. Keyboard actions never animate. |

Nothing loads from the network: fonts, icons, and art ship inside the app.

### Motion in the installed apps

- Use [the shared motion components](../design/flow/motion.slint) for sheets, bottom bars, expanding sections and scroll bounds. Commit a selection immediately. Keep the outgoing content and its dimensions intact through the last visible frame. A drag follows the pointer in window coordinates.
- Give each moving distance one owner. An expanding section controls its height and clips its content. Rows below it animate only their positions within the list. Keep the current scroll position whenever it still fits.
- Use [the Slint model helpers](../crates/slint-app/src/models.rs) for recurring data refreshes. Match rows by stable identity, so progress updates preserve focus and running animations.
- Sample intermediate frames with the Slint testing backend. [Settings](../crates/slint-app/tests/settings.rs) covers selection and reduced motion. [Transitions](../crates/slint-app/tests/transitions.rs) checks the selection bar, Undo and queue geometry. Run both with `cargo test --locked --manifest-path crates/slint-app/Cargo.toml --features production`.

## Main window

- **Top bar** holds the Downloads and Ready tabs with counts, plus Select all and Settings. When all active downloads pause, the round Pause all button switches to Resume all in place. It resumes paused downloads and leaves failures alone.
- **Hero** shows the octopus, the BodoDownload wordmark, the time until everything is here, and chips for finish time, speed, data left, and the in-progress count. A speed sparkline appears once it has data.
- **Paste field** adds a link to the default folder with the default connection count. A skeleton row appears at once and is replaced by the real row. The ⋯ button opens the full New download dialog with the link filled in.
- **Sections** are Downloading, Needs you, Paused, Up next, and Recently done (the last three, with See all). Each header has a round checkbox that selects the section.
- **Ready** is a sortable, searchable table of finished files with multi-select kind filters. In Ready and Recently done, click a finished row once to focus it. Double-click or press Enter to open the file in its default app. The folder button reveals the file. Use **⋯** for Details and other actions.
- **File dragging** starts on a completed file in either list. Drop it into a folder or an app to copy it. Dragging a selected file includes the other selected completed files. Dragging a file outside the selection copies just that file. BodoDownload keeps the originals in place.
- **Selection** starts with a drag from empty space, a checkbox, ⌘/Ctrl-click or Shift-click. Esc cancels a box selection. The selection bar shows the total and switches from Select all to Deselect all. Space pauses or resumes eligible downloads and Backspace asks to delete.
- **Cursors** use a hand on enabled actions and sortable headings, a text cursor in editors, and an arrow over empty space. A box selection uses a crosshair. During a file drag the destination indicates whether it accepts a copy.
- **Right-click** opens the row menu beside the pointer, leaving a gap even when the menu flips upward or to the left. Available actions depend on the state of the download. A row that is still pausing lists what it will accept once paused, because the menu doesn't change while it is open. The Delete shortcut shows the Mac backspace icon or Del on Windows and Linux.
- **Remove** takes a download out of the list. Selecting **Also delete the files** changes the confirmation to **Delete file** or **Delete files**. Desktop remembers the last choice. Running downloads stop. A toast offers **Undo** for 10 seconds before anything is removed, and queued downloads return to their places. The dialog warns when Undo would start a running download from the beginning.
- **Expired links**: a failed row whose server refused the link (HTTP 401, 403, 404, or 410) says so and offers a link button. **Refresh link…** in the row menu and **Refresh link** in Details do the same for any paused or failed download. Pasting a new link keeps the saved bytes; the engine checks it is the same file first.
- **Details** opens as a drawer from the right with the byte coverage map and transfer facts.

## Phone layout

- **Dock** floats at the bottom with Downloads, Ready, and Settings. While selecting, it turns into the selection bar.
- **Sort by** in Ready shows the current order. Pick a date, name, or size order in the sheet to sort and close it. Desktop keeps its sortable column headings.
- **Rows** open a finished file in one tap. Long-press a finished row to select it. Use **⋯** for other actions, including Details. Swipe left for Delete or right for Show in folder on finished files and Copy link on other downloads.
- **Details, Settings, and New download** open as full-screen pages with a back button. Android Back closes the topmost layer, then selection, then returns to Downloads.
- **File storage** is automatic. The app keeps partial downloads private. Finished files appear in Downloads / BodoDownload on Android and in the local BodoDownload folder in Files on iPhone and iPad. The folder button shows the matching folder in Ready. Removing a row on mobile keeps its file by default.
- The interface respects safe areas, the keyboard inset, and the reduced-motion preference.

## Flows

### Add a download

Paste a link into the paste field and press Return, or open the full dialog with ⋯ or ⌘/Ctrl+N. The dialog takes one URL and an optional filename. Desktop initializes the destination from the OS Downloads directory and offers a native folder picker. New download and browser handoff both offer **Connections** under **Download options**. Choose a preset or type 1–64 for this file. A single local download also accepts an optional 64-digit hexadecimal **SHA-256**. The app checks it before the file appears under its final name. **Downloads at once** in the queue edits the shared setting. When other devices are available, **Download on** chooses a target and returns to the form. Let the user submit as soon as the input is valid. Resolve server range support in the new row's **Preparing** state.

If the location is not writable, preserve the URL and entered filename and focus the destination field. If the final filename is already in use, offer to keep both or choose a new name. The default behavior preserves the existing file. A missing filename or unknown length still allows an ordinary download when a safe name can be inferred or provided.

### Manage a transfer

| State | Row and inspector behavior |
| --- | --- |
| Queued | Show the reason when known. Offer Pause or Cancel. Place manually queued items in their scheduled order. |
| Preparing | Show indeterminate progress and Cancel while checking the response. |
| Downloading | Show written bytes, total when available, live rate, ETA only with known length and enough samples, and Pause. |
| Retrying or waiting | Show why and the next attempt time when available. A user can pause or cancel pending work. |
| Paused | Freeze meaningful progress, clear ETA, and show Resume. Before pausing, ask for confirmation if progress would be lost. On desktop, offer **Change folder…** for paused and failed local downloads. While the file moves, only that download is locked. |
| Verifying or finalizing | Display the actual phase. Keep the final file action disabled until the durable completion event. |
| Completed | Show the final byte count. Offer Open and Show in folder. Keep Copy link separate. |
| Failed | Show a plain-language cause and one recovery action. Examples include **Choose a different folder**, **Retry**, and **Replace expired link**. |
| Canceled | Retain a history record. **Download again** creates a new item if supported. |

Canceling live work and discarding its partial data is a deliberate action. Clearing a history row is separate from deleting its output file. Downloaded executables never open automatically. Long file names can be read in full in transfer details.

### Read byte coverage

The byte map is a left-to-right address space. Ink means bytes were written, the accent marks work in flight when that signal is available, and a neutral track represents remaining bytes. Each range uses exact relative byte offsets. The coverage map answers which bytes are present. The active request count answers how much parallel work is happening. For assistive technologies, expose a short progress summary and a textual list of segments when expanded.

A full-coverage state alone does not mean completion. Verification and publication can still fail and remain visible phases. Speed reflects recent committed writes and returns to zero when paused or complete. If total size is unknown, use transferred bytes and rate without a percentage, byte map, or ETA.

### Recover

Use concise instructions beside the failed item and preserve that item in the queue. **Server doesn't support resuming. Resume starts from the beginning.** explains a fallback before it costs time. **The file changed on the server. Restart download.** explains why old ranges cannot be reused. **The destination is full. Free space or choose a different folder.** gives a concrete next action. Diagnostics can show transport and HTTP error codes while redacting authorization, cookies, and signed URL query strings.

### Configure

Settings groups rows under **Downloads**, **Appearance**, and **Integrations**. Each row shows its icon, name, current value, and down chevron. Selecting any row opens a bottom sheet inside the drawer or phone page, keeping the list in place.

**Downloads** uses the same editor for simultaneous downloads, connections per file, and the shared speed limit. Pick a preset to save and close, or type directly in the last row. Enter, closing the sheet, swiping down, tapping outside, and Android Back save a valid entry. Escape cancels the edit. A blank, incomplete, or invalid entry leaves the previous setting intact.

Choose **Unlimited** to remove the speed limit. **Connections per file** defaults to eight and accepts 1–64. Changes apply to active, queued and future downloads. Paused files use the new limit when resumed. Set a separate limit in **Download options** or **Details → Connections**. Choose **Use default** in Details to follow the shared setting again. For unrestricted local ranged downloads with at least 256 MiB left and a limit above two, the engine compares four-second samples. It returns to the previous connection count when an increase improves throughput by less than 12%. It remembers a lower count for that origin for five minutes. The server or file may support fewer requests. A transfer that cannot resume continues with a single request.

**Appearance** offers Mode (Auto, Light, or Dark) and Theme. **Integrations** includes browser setup on supported desktop builds and device pairing, receiving, and the desktop destination for received files.

New downloads use the filename extension to choose Compressed, Documents, Images, Music, Programs, Video or General. The add form previews that category and updates it when the filename changes. Desktop saves to `Downloads/BodoDownload/<category>` by default. Choosing a folder saves directly there. Ready filters by file type even for files saved elsewhere.

## Platform behavior and accessibility

- Keyboard focus follows the workflow. After an add dialog closes, focus returns to the queue. ⌘/Ctrl+L focuses the paste field in the installed app. The browser preview uses `/`. Tab moves through interactive controls. Escape closes the topmost modal or compact inspector. Navigation and state changes are usable without a pointer.
- Queue and dialog controls have explicit names. Updates announce state changes and errors, not every chunk or speed sample. Validate VoiceOver, Narrator, and Orca on the chosen webviews. Text and functional controls need AA contrast and must reflow at 200% zoom.
- Desktop can retain the visible window while transferring. A regular window is sufficient for the first release. A later background option needs a clear way to see and stop active transfers.
- Android shows a transfer notification during active work and publishes finished files to Downloads. Swiping the app away closes only its window. Active downloads continue under that notification, and opening the app again returns to the same queue. With nothing active, the swipe also ends the app. The notification stays for up to 15 minutes while queued downloads wait for a lost network. When Android’s daily limit for background transfers runs out, unfinished downloads pause until the user resumes them. The phone list and details can scroll independently of the dock. The native window reserves room for Android’s status bar, navigation controls, and keyboard.
- Prepare English and Persian strings before desktop beta and preserve the same action order and labels across platforms. Format rates and sizes with a consistent unit convention, timestamps in the user's locale, and plural forms for connections and transfers. Test longer labels and right-to-left reading before shipping localized builds.

## Acceptance examples

| Scenario | Expected result |
| --- | --- |
| First launch with no history | The octopus empty state and the paste field |
| Two downloads in progress | Aggregate rate, independent rows, meaningful focus and selection |
| Unknown total size | Show downloaded bytes and rate without a progress percentage or ETA. |
| Offline, suspended, or rate limited | Explain the reason and any scheduled retry. Keep Pause available. |
| File move or export fails | Do not show Completed before the final file is published. Preserve a recoverable state. |
| Long names and small windows | No clipped primary action. Filename, state, and pause remain reachable. |
| Keyboard or screen reader only | Add, inspect, pause, resume, reveal, and recover from a failure without mouse input. |
| Android keyboard is open | The URL field and the Start download action stay reachable. Back dismisses the keyboard first. |
| Android gesture or three-button navigation | The dock stays tappable above the system navigation area. |
| Mobile automatic saving | A completed file appears in its type folder and opens with one tap after relaunch. |

## Designed but not yet in the engine

The prototype on the design canvas also shows these. The app hides them until the engine supports them: reordering the queue (Later / Next), a global speed limit, a downloads-at-once limit, holding the queue, When done (notify or sleep), probing a link before adding it, the finish time of completed files, the tray menu, widgets, and system notifications.

[WCAG 2.2](https://www.w3.org/TR/WCAG22/), [Tauri webview versions](https://v2.tauri.app/reference/webview-versions/).

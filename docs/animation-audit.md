# Animation audit

One pass over every animation and transition in BodoDownload, running each skill in
[emilkowalski/skills](https://github.com/emilkowalski/skills) against the app's components in turn.
Each section below names the skill, what it found, and what changed. Values cite
`design/tokens.json` (curves and durations) and `design/README.md` (Motion and Gestures).

Checked in the browser preview (`pnpm dev`) with headless Chrome over CDP at 1280 × 800 and
390 × 844 (touch emulation), with `prefers-reduced-motion` both off and on. Exits were measured by
tracing the closing element every animation frame after the close action.

## Motion inventory (before this pass)

| Surface | File | Enter | Exit | Interruptible | Reduced motion |
| --- | --- | --- | --- | --- | --- |
| Context menu | `src/lib/ui/Menu.svelte` | keyframe 140 ms scale .96 from the click point | none: gone in 1 frame | no (keyframe) | fade |
| Settings / Details drawer (desktop) | `src/lib/ui/Panel.svelte` | keyframe 320 ms slide | none | no | fade |
| Drawer scrim | `src/lib/ui/Panel.svelte` | keyframe 200 ms + local `transition:fade` | none: the local transition never plays when App removes the panel | no | none |
| Settings / Details page (phone) | `src/lib/ui/Panel.svelte` | keyframe 320 ms slide | none | no | fade |
| Dialog card | `src/lib/ui/Modal.svelte` (bits-ui) | keyframe 200 ms scale .97 | none | no | fade |
| Dialog scrim | `src/lib/ui/Modal.svelte` | none: pops in | none | – | – |
| Dialog as phone page | `src/lib/ui/Modal.svelte` | keyframe 320 ms slide | none | no | fade |
| Action sheet (phone) | `src/lib/ui/ActionSheet.svelte` | keyframe 380 ms slide | none | no | **missing** |
| Toast | `src/lib/ui/Toast.svelte` | `@starting-style` 400 ms ease | none | yes | fade |
| Selection bar | `src/lib/ui/FloatingBar.svelte` | `@starting-style` 400 ms ease | none | yes | fade |
| Phone dock ↔ selection bar | `src/app/App.svelte` | dock swaps instantly | dock swaps instantly | – | – |
| Tooltip | `src/lib/ui/tooltip.ts`, `base.css` | 125 ms after 500 ms, instant when warm | 125 ms | yes | fade |
| Rows between sections | `src/app/App.svelte` | crossfade + flip 280 ms | crossfade | yes (Svelte) | instant |
| Sent rows | `src/app/App.svelte` | `in:fade` 150 ms | none | – | same |
| Pending rows | `src/features/downloads/PendingRow.svelte` | keyframe 240 ms | none | no | fade |
| Section groups | `src/app/App.svelte` | pop in | pop out; groups below jump | – | – |
| Progress fill | `downloads.css` `.row .fill` | `width` 900 ms linear (layout) | – | yes | off |
| Phone overall bar | `shell.css` `.pbar i` | `clip-path` 1 s linear | – | yes | off |
| Finished flash | `downloads.css` `.row.landed` | 1.4 s background | – | – | **missing** |
| Swipe row | `SwipeRow.svelte` | finger 1:1, 280 ms drawer settle | – | grabbing mid-settle jumps | 150 ms |
| Sheet drag-to-dismiss | `design/README.md` › Gestures | documented, **not built** | – | – | – |
| Press feedback | `Button` .97, `IconButton` .95, `.swatch.more` .95 | 120 ms | – | yes | – |
| Switch | `Switch.svelte` | 160 ms knob | – | yes | – |
| Theme picker | `Settings.svelte` | WAAPI height + 30 ms cascade | reverse height, no tile exit | yes | fade |
| Pairing success | `Devices.svelte` `.paired .ok` | keyframe pop 320 ms | – | – | fade |
| QR scan frame | `Devices.svelte` | `@starting-style` 200 ms | none | – | off |
| Windows native queue | `crates/windows-native` | no motion at all: hover, selection, notices snap | – | – | – |
| Extension popup | `browser/chrome/popup.css` | switch 160 ms, press .97, status pulse | – | yes | handled |
| Website | `site/src/styles` | its own system (`--ease-ui`, reveal on scroll, scenes) | – | – | handled |

## Skills

### 1. improve-animations (codebase audit)

Recon: Svelte 5 runes, bits-ui for the dialog, no motion library. Curves and durations are tokens in
`design/tokens.json`, but several durations were typed by hand (150, 160, 200 ms). Personality:
a crisp utility; frequent surfaces (rows, menus) must stay quick.

| # | Severity | Category | Location | Finding | Fix |
| --- | --- | --- | --- | --- | --- |
| 1 | HIGH | Interruptibility / exits | `Menu`, `Panel`, `Modal`, `ActionSheet`, `Toast`, `FloatingBar` | Every overlay animates in and vanishes in one frame on close (traced). Keyframe enters restart from zero if reopened. | Shared transitions in `src/lib/ui/motion.ts`; bits-ui dialogs use `data-starting-style` / `data-ending-style` transitions. |
| 2 | HIGH | Purpose | `Panel.svelte` scrim | Local `transition:fade` never runs: App removes the whole panel, so the scrim pops out. | Global transition on the panel. |
| 3 | MEDIUM | Accessibility | `ActionSheet.svelte` | 380 ms slide with no reduced-motion rule. | Reduced motion fades. |
| 4 | MEDIUM | Performance | `downloads.css` `.row .fill` | Progress animates `width` (layout every frame, on every active row). | `clip-path: inset()` like the phone bar. |
| 5 | MEDIUM | Missed / layout | `App.svelte` sections | Section groups pop in and out, so every group below jumps while rows glide. | Groups move with flip and fade in and out. |
| 6 | MEDIUM | Interruptibility | `SwipeRow.svelte` | Touching a row mid-settle starts from the target, not where the row is, so it jumps. | Start from the current transform. |
| 7 | MEDIUM | Gestures | `ActionSheet.svelte` | Drag-down-to-dismiss documented in `design/README.md`, not built; `touch-action: none` with no handler. | Build it with the documented thresholds. |
| 8 | LOW | Cohesion / tokens | many | Hand-typed 150/160/200 ms beside tokens; reduced-motion fade is 150 ms in eight places. | Add `fade`, `modal`, `scrim`, `toggle` duration tokens and use them. |
| 9 | LOW | Exits | `PendingRow`, sent rows | Pending and sent rows enter but disappear instantly. | Same list transition as download rows. |
| 10 | LOW | Phone | `App.svelte` dock | Dock and selection bar swap in one frame. | Cross-slide the two. |

Missed opportunities: the phone dock ↔ selection bar swap (10), section groups (5).
Everything here was carried out below (the skill itself only plans; this pass also executes).

**Changed** (commits "Menus, panels, dialogs and toasts fade and slide out…", "Drag the action sheet down…",
"Downloads glide between sections…"): findings 1–10 above.

- `src/lib/ui/motion.ts` holds the shared transitions (`fade`, `slideIn`, `pop`, `rise`, `row`,
  `collapse`) and a cubic-bezier solver fed by the new `EASE` export, so code-driven motion uses the
  same curves as CSS. They run as `transition:…|global`, which plays on exit and reverses mid-way.
- bits-ui dialogs: `@starting-style` enters, `[data-ending-style]` exits (bits-ui waits for them).
- Rows moving between sections are global, so the last row of a section still glides; changes to
  more than three rows at once, tab switches and layout changes run without motion, as
  `design/README.md` already required.
- Progress fills use `clip-path: inset()` instead of `width`.
- New tokens: `duration.fade` 150, `duration.toggle` 160, `duration.modal` 200, `ease.toast`. The
  extension's `tokens.css` now carries durations too.

Measured after (desktop, close → gone): menu 145 ms, drawer 413 ms incl. 320 ms slide, dialog
296 ms, toast 431 ms, selection bar 393 ms; phone page 434 ms, sheet 495 ms. Before: one frame each.

### 2. review-animations (read from GitHub; not installed)

Reviewed every motion surface, including this pass's own changes, against its ten standards.

| Before | After | Why |
| --- | --- | --- |
| ⌘A raised the selection bar over 400 ms; Escape and Enter animated menus, drawers and dialogs out | Overlays opened or closed by a key appear and go at once (`fromKeyboard()` in `motion.ts`, `:root[data-keyed]` for the dialog) | Standard 2: keyboard actions are never animated; `design/README.md` says the same. Measured: Escape closes the menu in 3 ms, a click away in 159 ms. |
| Row crossfade and flip on Svelte's `cubicInOut` | `ease.in-out` token `cubic-bezier(0.77, 0, 0.175, 1)` | Standard 3: built-in curves are too weak; the token is the documented "moving on screen" curve. |
| Crossfade 280 / 240 ms typed in `App.svelte` | `DURATION.row_move` / `row_enter` | Cohesion: one source for timings. |
| Popup switch knob and press shrink turned off with every transition under reduced motion | Colour change kept, movement dropped | Standard 8: reduced motion is gentler, not zero. |
| App switch knob slid under reduced motion | Knob jumps, track colour still fades | Standard 8. |

Approved as they are: tooltip (500 ms delay, instant when warm, scales from its side), menu origin at
the click point, press scales (0.97 / 0.95), toast and bars on Sonner's 400 ms ease, progress on linear,
hover motion gated behind `(hover: hover) and (pointer: fine)`. Verdict after changes: **approve**.

### 3. interrupt-ui (read from GitHub; not installed)

Each overlay was opened, closed at about 30 % of its entry, and reopened at about 70 % of its exit,
recording opacity and transform every frame (full speed, then with reduced motion).

| Where | Interrupted by | What happened | Fix |
| --- | --- | --- | --- |
| Every overlay (before this pass) | Closing while opening | Jumped to gone in one frame; reopening restarted the keyframe from zero | Transitions that reverse from the current value (`motion.ts`, `Modal.svelte`) |
| Delete / fresh-link / pair dialogs | Clicking the page while the dialog fades | Click lost for 200 ms: the fading scrim still caught it (bits-ui sets `pointer-events` inline) | `pointer-events: none !important` on `[data-ending-style]` (`Modal.svelte`) |
| Action sheet | Lifting the finger after the long-press that opened it | The browser's late click landed on the new scrim and closed the sheet | Click swallowing waits for that click (up to 350 ms) instead of one tick (`dragSelect.ts` `swallowNextClick`) |
| Swiped row | Touching it while it settles | Started from where it was heading, so it jumped | Starts from its current transform (`SwipeRow.svelte`) |
| Context menu | Right-clicking again while it fades | Would have reopened at the old point; its key handler also swallowed the next Escape | Placement follows the point; an inert (outgoing) menu ignores keys and clicks (`Menu.svelte`) |

After the fixes, the largest single-frame change in each interrupted run is the curve's own fast
start (drawer 0.21, dialog 0.44, menu 0.61 of full presence per frame with the strong ease-out),
with no reversals that skip. Five pointer toggles of Settings in one second end open with one
drawer and one scrim. Clicks go through a closing drawer and a closing dialog.

Not breaking: tooltip (warm handoff), switch, theme picker height (WAAPI is cancelled and restarted
from the current height), toast replacing a toast (the same element updates).
Needs a real finger: the sheet fling and the swipe-row catch were driven with emulated touch only.


### 4. fix-layout-shift (read from GitHub; not installed)

Recorded with a layout-shift observer in headless Chrome. Settings:

- Cache off and Slow 4G (562 ms latency, 1.44 Mbps).
- 1280×800 desktop, and 390×844 phone with touch and 4× CPU throttle.
- Flows: page load, hovering rows, 4 s of progress ticks, select, Escape, open and close Settings, open and close Add, pause a download, and switching to the second tab and back. In the first run the tab flow matched nothing, because the tabs' text is a count; it was fixed and re-run.

| # | Severity | Where | What moved | Cause | Fix |
| --- | --- | --- | --- | --- | --- |
| 1 | Jump | Phone header | Progress bar segments slid 23–43 px sideways about 0.8 s after a pause, with no input | Segments were ordered by state, so a paused download moved to another slot | Segments keep the order the downloads were added (`App.svelte` `phoneBar`). **This is a behaviour change, not just motion:** the bar no longer groups segments by section. Flagged for Farhan |
| 2 | Jitter | Every page, load | Headline, top-bar tag and row meta moved 3–5 px | Geist swapped in late over the fallback font | Preload both Geist files (`index.html`); Vite points them at the same hashed assets the CSS uses |

After the fixes, the remaining shifts are all caused by the user:

- On desktop, the headline moves 4 px within 500 ms of pressing pause, because the number changes.
- On desktop, the page width changes on a tab switch, and on the phone the preview tag moves.

The re-run also caught a regression from this pass: the phone header's new collapse played when the
first data arrived, sliding the sections down 67 px during load. Fix: the first data counts as a
view change, which is instant (see the note at the end of this file).

Checked with nothing to fix:

- Every changing number uses `tabular-nums`: the headline, percent, row meta, tab counts and pills.
- Toasts, the selection bar and the dock are fixed overlays.
- Hover changes only colour or transform, never a border.
- Opening a dialog makes bits-ui set `overflow: hidden` on body and pad it by the measured scrollbar width.

Not verified: that padding on Windows, where WebView2 shows classic scrollbars. This Mac only has overlay scrollbars.
The drawer and menu don't lock scroll, so the page can't shift behind them.

### 5. break-ui

The worst-case data was aimed at the animated surfaces. It went in through the same boundary the preview uses: the preview's `addDownload`.

| # | Worst case | What broke | Fix |
| --- | --- | --- | --- |
| 1 | 511 downloads, select all, pause | One 259–405 ms frame. Crossfade measured every row (`getBoundingClientRect`: 107 ms of forced layout) even though quiet updates run it at duration 0 | Quiet updates skip crossfade entirely: `glide()` returns `instant` (`App.svelte`). The worst frame is now 130–156 ms, which is Svelte moving 500 rows between sections |
| 2 | Same queue with reduced motion, one row paused | Row snapped to its new section (crossfade at duration 0) | Under reduced motion a moving row fades out and in over 150 ms (`row` → `fadeOnly`), per design/README.md |

Checked with nothing to fix:

- 511 rows idle and while scrolling: no frame over 17 ms.
- One row paused among 511: worst frame 33–67 ms, the same before and after.
- The longest file names: the toast clamps to 2 lines inside `min(92vw, 480px)`, and the sheet and menu titles truncate.
- A menu at the screen's corner flips to stay on screen.
- The sheet's actions are a single row of tiles about 150 px tall, so it can't outgrow even a 360 px-tall landscape phone. Phones wider than 840 px get the desktop layout.

### 6. emil-design-eng

| Before | After | Why |
| --- | --- | --- |
| Sheet action: only the disc scaled, and only when the finger landed on it; pressing the label gave no feedback | `button:active .ib { scale(0.95) }` (`SheetAction.svelte`) | Every pressable thing must answer the press, wherever it's touched |

Already right, verified in code:

- Press scale: `Button` 0.97 and `IconButton` 0.95, both on `--dur-press` with ease-out.
- The menu scales from the click point (`--origin`); dialogs stay centred.
- The tooltip delays once, then hands off instantly to the next tooltip.
- Hover motion is gated on `(hover: hover) and (pointer: fine)`.
- No `transition: all`, no `ease-in`, no `scale(0)`.
- Overlays use transitions; keyframes are left only where nothing can interrupt them: the finished flash, the row-enter fallback, the paired check and the stepper's error flash.

Left as is on purpose:

- Chips, Segmented and the tabs have no press scale. They switch filters and tabs, which design/README.md says are never animated, and their colour change is the feedback.
- Exits run at the same speed as entrances, not faster. Overlays use one reversible transition so that closing mid-open reverses smoothly (interrupt-ui), and splitting it into `in:`/`out:` to make the exit faster would bring the jump back.

### 7. choreograph

The only group entrance in the app is the theme grid in Settings, which opens and closes with "All themes" and "Fewer".

| Role | Element | Before | After |
| --- | --- | --- | --- |
| Lead | Container height | WAAPI height, 280 ms ease-out | Unchanged; it carries the tiles |
| Support | Tiles | Uniform 30 ms steps, ending after about 420 ms | Gaps shrink: 0, 18, 31, 40, 46, 50, 53 ms. Capped at the sixth tile, so it ends within 300 ms (remove-animations trimmed it from 340 ms) |
| Decoration | Group labels, note | Scaled in like the tiles | Fade only |
| — | Toggled from the keyboard | Played the whole cascade | No animation (`fromKeyboard()`, `Settings.svelte`) |

Everything else already enters as one piece:

- Drawers, dialogs and the sheet slide or fade as one, and their content is already there inside.
- A row changing section, its section and the sections below it move together on one 280 ms ease-in-out (crossfade plus flip). The emptied section fades in place.
- The scrim and the panel above it start together.
- Nothing staggers out; every exit is simultaneous.

### 8. gestures

The action sheet (drag down to dismiss) and the phone row (swipe to act, long-press for the sheet) were checked against the track and release rules.

| # | What was wrong | Fix |
| --- | --- | --- |
| 1 | Releasing a dragged sheet flashed it back to rest for one frame, and the scrim flashed to full, before the exit began. `slide`/`dim` cleared the inline transform and opacity before Svelte's animation took over (a regression from this pass) | Keep the inline values; the animation overrides them. The exit path is now 30 → 40 → 52 … → gone, with the scrim at 0.80 → 0.73 → 0.48 … (`ActionSheet.svelte`) |
| 2 | A flicked sheet always took the full 380 ms to leave, whatever the speed of the flick | The exit duration comes from the release speed: 2.25 × remaining ÷ velocity, clamped to 150–380 ms. 2.25 is the drawer curve's starting slope, so the sheet leaves at the finger's speed. Measured as the applied animation duration: 338 ms after a fast flick, 380 ms after a slow drag |
| 3 | A second finger moved the sheet or the row: the window listeners didn't filter by pointer | Only the primary pointer starts a drag, and move/up ignore other pointer ids (`ActionSheet.svelte`, `SwipeRow.svelte`). Measured: the second finger leaves the sheet at 20 → 20 |

Already right:

- Both track 1:1 by writing `transform` directly on the element, with no state per move.
- Both rubber-band past their limits (offset^0.7).
- Both dismiss on distance or a flick.
- The sheet's scrim opacity is derived from the drag offset.
- Both can be caught mid-settle.
- `touch-action: pan-y` on swipe rows and `none` on the sheet.
- Under reduced motion, tracking stays and settling becomes a 150 ms change.

No bounce on release: the app's design uses the drawer curve rather than springs, and the skill allows a short, fast settle.

Needs a real phone: the fling speeds and how the rubber-band feels were driven with emulated touch only.

### 9. animation-performance

| # | Cause | Where | Fix | Measured |
| --- | --- | --- | --- | --- |
| 1 | `will-change: transform` on every phone row: a layer per row whether it moves or not | `downloads.css` `.swipe > .row` | `will-change` is set only while a row is off rest (`SwipeRow.svelte` `setX`) | 211-row queue on the phone: 120 layers (10 M px) → 6 layers (7 M px). The swipe still tracks and settles (−96 → −84; +12 → 0) |
| 2 | (Earlier in this pass) progress fills animated `width`, a layout every frame for every downloading row | `Row.svelte`, `SentRow.svelte` | A `clip-path: inset()` reveal on a full-size fill. Paused fills are striped, so `scaleX` would stretch the stripes | 5 s idle with downloads ticking: 7 layouts and 2 ms of layout on desktop, 4 layouts on the phone. That is one per poll, not one per frame; main thread under 1 % busy |
| 3 | (Earlier) crossfade measured every row during quiet bulk updates | `App.svelte` | See break-ui #1 | Worst frame 405 → 156 ms |

Animations on layout properties that stay, each with a reason:

- `collapse` animates `height` and a negative `margin-bottom` on a pending row and a sent row entering or leaving. The rows below should move with it, and they are few and rare.
- The theme grid's WAAPI `height` resize is rare, and its content is absolutely clipped while it runs.

The `finished` flash animates `background` once for 1.4 s. The unused `.shim` shimmer animates `background-position`, but nothing renders it.

Everything else is transform or opacity on CSS transitions or WAAPI, off the main thread: overlays, toasts, the selection bar, the dock, row glides, presses and the sheet.

Not verified: measured in headless Chrome on an M-series Mac. Frame pacing on a low-end Android phone and in WebView2 on Windows still needs a recording on that hardware.

### 10. remove-animations

Every animation was walked through the skill's gate.

| Animation | Branch that decided it | Result |
| --- | --- | --- |
| Phone dock tab: background and colour fade on switch | Core navigation, seen 100+ times a day; design/README.md: tabs never animate | **Deleted** (`shell.css`). The desktop tabs already switched instantly |
| Theme grid cascade: 337 ms in total | Rare, but over the 300 ms budget | **Reduced** to a 60 ms delay scale, so it ends by 300 ms |
| Overlays opened or closed by a key (Escape, ⌘A, ⌘N, Enter) | Keyboard | Deleted earlier in this pass (`fromKeyboard`, `:root[data-keyed]`) |
| Tab, filter and sort changes; bulk changes to more than 3 rows | Navigation, high frequency | Instant (`quiet`) |
| Progress fill (900 ms linear) | Functional data, but it shows a real change in value | Kept |
| Finished flash (1.4 s) | Success moment, documented in design/README.md | Kept |
| Row enters, row changes section | Feedback and spatial consistency, a few times a day | Kept |
| Hover | Colour and opacity only, `--dur-press` | Kept |
| Loading shimmer (`.shim`) | State indication while a link is checked; static under reduced motion | Kept |
| Drawer, sheet, dialog, toast, menu, selection bar | Spatial consistency, within their exceptions | Kept |

### 11. find-animation-opportunities

Candidates were things that appear or vanish with no motion. These passed the gate (occasional, and a jarring change with no user cause) and were built:

| # | Where | Frequency | Purpose | Built | Measured |
| --- | --- | --- | --- | --- | --- |
| 1 | Phone header: progress bar and pills disappear when the last unfinished download goes | A few times a day | Preventing a jarring change: everything below jumped 26 px | `transition:collapse` on `.pbar` and `.pills` (`App.svelte`) | Paste field eases from y 184 → 166 → 161 → 159 → 158 |
| 2 | "On your other devices" section | When a file is sent or dismissed | Its header popped in before its row and out after it | `transition:collapse` on the section | Next section eases from y 476 → 404 → 364 → 347 → 338, gap included |
| 3 | Empty state ("Nothing here yet") | Rare | It appeared at full strength while the last row was still leaving | `in:row` (opacity plus a 6 px rise; a fade under reduced motion), no exit | Code-checked |

Rejected:

- The hero number, speed, time left and percent: functional data; the design says never animate them.
- The facts row and sparkline in the desktop hero: they appear while a download starts, and the row's own glide already carries that moment.
- Tab content: navigation.
- Paste-bar hints: owned by another change in flight.

### 12. animate

Every motion built in this pass went through the skill's order: should it animate, then purpose, tool, properties, curve and duration, interruption, exit.

| Motion | Animate? | Purpose | Tool | Properties | Curve / duration | Interrupt | Exit |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Menu | Yes (pointer); no (keyboard) | Spatial: from the click | Svelte `transition` (WAAPI) | opacity, scale 0.96 from the click point | ease-out 140 ms | Reverses | Same path |
| Drawers | Yes; no from keys | Spatial: from the edge | Svelte `transition` | translateX(100%) | drawer curve 320 ms | Reverses | Back to the edge |
| Dialogs | Yes; no from keys | State | CSS transitions on bits-ui presence | opacity, scale 0.97 | ease-out 200 ms | Reverses; clicks pass through while it closes | Same |
| Toast, selection bar, dock | Yes | Spatial: from the bottom edge | Svelte `transition` | translate, opacity | toast `ease` 400 ms | Reverses | Sinks back |
| Sheet | Yes | Gesture | Pointer + CSS transition, Svelte exit | translateY, scrim opacity tied to the offset | drawer curve 380 ms; a flick leaves at finger speed | Can be caught | From the release point |
| Rows changing section | Yes, at most 3 at a time | Spatial | crossfade + flip | transform, opacity | ease-in-out 280 ms | Retargets | Into the new section |
| Rows above the list, header bar | Yes | Prevent a jump | Svelte `transition` | height, margin, opacity (the neighbours must move) | ease-out 240 ms | Reverses | Collapses |

Not animated, by decision:

- The selection bar's width when Pause or Resume appears or goes. The bar omits actions that don't apply, a documented choice in `SelectionBar.svelte`. Its contents change with every click on a row, tens of times a day, so it stays instant.
- The count is tabular, so the bar's width only changes when the count gains a digit (9 → 10).

### 13. mobile-native

Nothing to fix. Each check was verified in code, and the long-press also in emulation:

| Check | State |
| --- | --- |
| Sticky hover after a tap | Row, section-head and button hovers are inside `(hover: hover) and (pointer: fine)`. The context menu's hover is ungated, but a tap closes the menu |
| Tap flash | `-webkit-tap-highlight-color: transparent` (`base.css`) |
| Height | The phone shell uses `100dvh`. `100vh` is only on the desktop `.app` |
| Input zoom | Inputs are 16 px on WebKit touch (`base.css`); no `maximum-scale` |
| Laggy tap | Press feedback runs on `:active`, and the swipe and sheet start on `pointerdown` |
| Notch | `viewport-fit=cover`, with `env(safe-area-inset-*)` on the shell, dock and sheet |
| Long-press selecting text | Row text is `user-select: none`; a 900 ms emulated long-press opens the sheet with an empty selection |
| Gesture axis | `touch-action: pan-y` on swipe rows, `none` on the sheet and on the select box while drag-selecting |
| Status bar | `theme-color` follows the active theme at runtime (`theme.ts`) |
| Overscroll | Left as the platform's bounce, which native lists have too |

Needs a real phone: everything above was emulated in Chrome.

### 14. apple-design

| Principle | Finding | Change |
| --- | --- | --- |
| Velocity handoff | A released swipe row always settled in 280 ms, however fast the finger was moving | A row released toward where it settles leaves at the finger's speed: 2.25 × distance ÷ velocity, clamped to 150–280 ms (`SwipeRow.svelte` `setX`). Measured as the applied transition: 150 ms on a fast release toward open, 280 ms on a slow one. The sheet's exit got the same treatment under gestures |
| Respond on pointer-down | Presses use `:active`; the swipe, sheet and long-press timer start on `pointerdown` | — |
| 1:1 tracking, rubber-banding, catch mid-flight, animate from the presentation value | Done in gestures and interrupt-ui (the swipe row and sheet read their computed transform when caught) | — |
| Symmetric paths, anchored origins | The drawer leaves to the right and the sheet down; the toast, bar and dock sink to the bottom; the menu scales from the click | — |
| Haptics | Long-press and arming a full swipe call `navigator.vibrate` | — |
| Springs | The app uses tokenised bezier curves (drawer curve for gestures), not springs. design/README.md makes that choice and the skill's velocity rule is met by the handoff above, so no spring library was added | Recorded |

Out of scope here (colours and materials):

- The glass top bar doesn't yet respond to `prefers-reduced-transparency`.
- Glass surfaces fade rather than "materialise" with blur. Animating `backdrop-filter` would cost frames in WebView2 and on Android.

### 15. ask-sonner

BodoDownload has no React, so there is no Sonner to install. Its toast was checked against Sonner's behaviour instead.

| Sonner behaviour | Before | After |
| --- | --- | --- |
| Timer pauses while hovered or focused | Kept counting: a toast with Undo could vanish under the pointer | Pauses on pointer or focus and resumes with the time left (at least 1.5 s) (`Toast.svelte` `onHold`, `App.svelte` `holdToast`). Measured: hovered 5 s, still shown; gone 4.5 s after leaving |
| Timer pauses while the page is hidden | Kept counting | Paused while `document.hidden` (code-checked; not exercised) |
| Enter and exit from the same edge, 400 ms `ease`, interruptible | Done earlier in this pass (`rise`, a transition rather than keyframes) | — |
| Moves when the bottom offset changes (dock or selection bar) | Done earlier (transitioned `translate`) | — |
| `role="status"` | Present | — |

Not adopted:

- Stacking: the app shows one toast at a time and replaces its text, by design.
- Swipe-to-dismiss on the phone: a new gesture, so it's left as a suggestion.

### 16. write-swift

`src-tauri/gen/apple/Sources/bododownload/Files.swift` has one piece of motion: `host.present(picker, animated: true)` for the Files export sheet. UIKit presents it with the system sheet animation and honours Reduce Motion itself, so there is nothing to change. The rest of the file was read against the skill:

- UI work is isolated to `@MainActor`, and the C entry point hops in with `Task { @MainActor in }`.
- A single `active` presenter guards double presentation.
- Each path reports back exactly once (`finish` checks identity).
- Nothing was changed. Swift can't be built here, and the file isn't motion.

### 17. pick-ui-library (recommendation only; nothing added)

The skill's list is for React. BodoDownload is Svelte 5 with bits-ui, which is a Svelte port of the same headless-primitive idea as the list's base-ui. Task by task:

| Need | What the app does | Recommendation |
| --- | --- | --- |
| Dialogs, popovers, primitives | bits-ui (installed) | Keep. It already gives presence with `data-starting-style` / `data-ending-style`, which this pass uses for exits |
| Toasts | Own `Toast.svelte`, now with Sonner's timing, hover pause and transitions | Keep. Sonner is React-only; svelte-sonner would add a stack the design doesn't want |
| Springs, layout and exit animation | Svelte transitions, crossfade and flip, plus WAAPI. All motion goes through `src/lib/ui/motion.ts`, using the token curves | **No library needed today.** If springs are ever wanted (gesture release with real momentum), use **`motion`'s framework-free `animate()`** (WAAPI-backed, works from Svelte actions) instead of a Svelte-specific port |
| Virtualising long lists | Not virtualised; 511 rows idle at 17 ms frames | Not now. Virtualisation would break the row crossfade and flip, and the list stays fast at realistic sizes. Revisit past roughly 2,000 rows with `virtua` (it supports Svelte) |
| Animated numbers | Not animated, deliberately: speed, time left and percent never animate | — |

### 18. prototype

Target found: whether the selection bar should keep a fixed width, with Pause and Resume always present but disabled, instead of omitting actions that don't apply. Options would be omit (today), disabled-but-present, or width easing. Not built: every option except today's changes the bar's look, the brief rules out visual changes ("motion only, plus layout shift"), and the omission is documented in the component. Worth a picker if Farhan wants to revisit it.

### 19. learn-taste (proposals; nothing written)

The corrections in this pass came from Farhan's brief. These rules would stop them coming back. Per the skill, they are proposed, not written, until approved:

| Rule (proposed for the Motion section of design/README.md) | Why (from the brief) | Make it a check |
| --- | --- | --- |
| Overlays enter and leave through `src/lib/ui/motion.ts` transitions, or bits-ui presence. No `@keyframes` entrances on anything that can close | "Things animate in but have no exit" | `scripts/design/lint.mjs`: flag `animation:` in `src/lib/ui/*.svelte` outside an allowlist (finished flash, stepper error flash) |
| Transitions on elements inside `{#if}` overlays use `|global` | A local transition is skipped when a parent block removes it: Panel's scrim had no exit | Lint: `transition:(fade|slideIn|pop|rise|collapse)(?!\|global)` in `src/lib/ui` and `src/app` |
| Opening or closing anything from a key is instant | Keyboard actions must never animate | Covered by `fromKeyboard()` and `:root[data-keyed]`; a check is not practical |

### 20. animation-vocabulary

The exact terms for this app's motion, for prompting designers or agents:

| What happens | Term |
| --- | --- |
| The menu grows from the click | Pop in, origin-aware scale |
| The drawer slides in from the edge | Slide in (drawer) |
| The dialog fades and scales | Fade and scale (zoom in) |
| The toast and bar rise from the bottom | Slide up |
| A row moves to another section | Shared-element transition (crossfade) plus FLIP |
| Rows below close the gap | Layout animation (collapse) |
| The sheet follows the finger | Direct manipulation, 1:1 tracking |
| Pulling past the edge resists | Rubber-banding |
| A quick flick dismisses | Momentum dismissal (flick) |
| Catching a moving sheet | Interruptible animation |
| The theme tiles cascade | Stagger with decreasing delays |
| The progress fill | Clip-path reveal (linear) |
| The finished row glows once | Highlight flash |
| The loading placeholder | Shimmer skeleton |

### 21. ask-emil (router)

It sends idea → build (animate, choreograph, gestures, ask-sonner) → break (break-ui, review-animations, mobile-native, animation-performance, fix-layout-shift, interrupt-ui) → learn-taste, with improve-animations, find-animation-opportunities and remove-animations for upkeep. Every skill on that route ran above, in that order or one close to it.

### Skipped

- **animate-expo**: React Native and Expo only. BodoDownload's phone apps are Tauri, with the same Svelte web UI, so the web skills cover them.

## Other surfaces

### Browser extension popup (`browser/chrome`)

It matches the app:

- The switch uses `--dur-toggle` and ease-out; the button press is scale 0.97 on `--dur-press`. Both use tokens generated from `design/tokens.json`, which now also emits durations for the extension.
- The "checking" dot pulses only while a check runs.
- Under reduced motion the knob slide, the press and the pulse stop, and colour changes stay.
- The popup has no overlays, so nothing needs an exit.

### Site (`site/`)

The site has its own motion system and the latitude a marketing page gets: hero entrances, a demo queue and one-shot close-up scenes, all gated on reduced motion. One fix:

| Before | After | Why |
| --- | --- | --- |
| Explore menu: keyframe rise on open, gone in one frame on close | `::details-content` opacity with `content-visibility … allow-discrete`, and a translate on the menu itself, both as transitions with `@starting-style`. The same pattern as the FAQ (`landing.css`) | It had no exit and couldn't be interrupted. A transform on `::details-content` would re-anchor the absolutely positioned menu, so the movement sits on the menu |

Verified on the built site in headless Chrome: on close the menu sinks 70 → 78 px while fading 1 → 0, and only then hides. Reduced motion turns it off through `.lnav *` and the new `.explore::details-content` rule.

### Windows native queue (`crates/windows-native`)

It has no animation at all:

- The status clock ticks at 180 ms and 500 ms.
- The notice stays up for 5 s.
- Hover changes immediately.

Matching the Svelte UI would need a frame-timed tween loop in the Win32 paint path, along with the native layout tests. That can't be written responsibly without a Windows machine to watch it on: there's no cargo here, and the brief says not to use Farhan's PC. **Not changed and not verified**; it's left as a follow-up for a session with Windows access.

## Note: view changes are instant (fixed during review)

Transitions marked `|global` also play when an enclosing block is swapped. In the first version of
this pass, switching tabs on the phone or resizing across 840 px kept the old view on screen for its
240 ms collapse and rise: two paste fields and twelve sections at once. Now `hush()` in `motion.ts`
makes every shared transition instant for the two frames of a view change. `App.svelte` calls it
when the tab, the layout or the first-load state changes. Measured per frame:

- Phone Downloads → Ready → Downloads, and a resize to desktop: the old view is gone in the first frame, with no running animations.
- Dismissing a sent row, the phone header collapsing, and a row gliding between sections still animate as before.

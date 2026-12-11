# BodoDownload — Flow design system

Flow is BodoDownload's interface for desktop (macOS, Windows, Linux) and phones (Android now, iOS later). The prototype draws the phone as an iPhone; the same rules apply to Android. This folder is the source of truth for how it looks, moves and behaves. The interactive prototype and every board live on the design canvas: <https://claude.ai/artifact/Tew5nApeTFbaZ4wSTzpRh9>.

| File | What it is |
| --- | --- |
| [`tokens.json`](tokens.json) | Every value the app uses: colour roles, file-kind colours, type, space, radius, easing, durations, gesture thresholds. Lime (light) values. |
| [`themes.json`](themes.json) | The 19 themes. Each one supplies values for the colour roles and four kind hues. |
| [`brand/`](brand) | App icon (octopus on lime), one-colour icon, and the black template icon for the menu bar and tray. |
| [`boards/`](boards) | Static copies of the four design-system boards. Open in a browser. |

The app is Tauri: Rust engine, Svelte webview. `src/theme.ts` carries the themes and `src/flow.css` the tokens; keep them in step with `tokens.json` and `themes.json` rather than copying values into components.

## Principles

1. **Show where things went.** Motion only explains change: a row glides to its new section, a finished file flashes once.
2. **Icons first, words where they help.** Repeated actions are icon-only (with tooltip and accessibility label). Section headers, dialogs and failures use words.
3. **Type any number.** Every stepper, limit and preset also accepts a typed value.
4. **Undo over confirm.** Removing rows gives Undo. Only deleting files from disk asks first, like IDM, with an "Also delete the files" switch that remembers your choice.
5. **Say why, offer a fix.** "No response · retrying in 6 s", never "Download failed".
6. **Hide what doesn't apply.** No disabled controls; show only the actions that make sense for the row's state.
7. **One look per control.** A new control matches the existing one of its kind: shape, icon style, contrast. Checkboxes are always round.

## Colour

Views ask for a role; the theme answers with a value.

| Role | Used for | Lime | Lime Night |
| --- | --- | --- | --- |
| `bg` | Window background | `#f3f1ea` | `#111110` |
| `surface` | Rows, cards, fields | `#ffffff` | `#1c1b19` |
| `sheet` | Sheets, drawers, dialogs | `#fbfaf6` | `#1c1b19` |
| `ink` | Text, icons, dark chrome | `#111110` | `#f3f1ea` |
| `ink-2` / `mute` | Secondary / tertiary text | `#45433d` / `#6b685f` | `#a29e93` |
| `line` / `fill` | Hairlines / soft control fill | ink at 8 % / 6 % | bg-ink at 10 % / 8 % |
| `accent` | The one action colour: add, selected, on | `#c6f36d` | `#c6f36d` |
| `on-accent` | Text and icons on accent | `#111110` | `#111110` |
| `danger` | Delete, failed | `#e5484d` | `#ff8a7a` |

- Accent marks exactly one thing per area. It is never decoration.
- Every text role passes 4.5:1 on every background in all 19 themes. Keep that check in CI.
- **File kinds** colour the row's progress fill: video orange, disk image lime, data blue, audio violet, document red, archive yellow, image mint, other neutral. Themes remap them to their own four hues; mono themes use greys; E-ink uses hatching.

## Type

Geist for everything, Geist Mono only for code-like text. Every number that changes uses tabular figures.

| Token | Size / line | Weight | Use |
| --- | --- | --- | --- |
| `display` | Mac 88, iPhone 60 | 600, −0.05em | Time until everything is here. One per screen. |
| `title` | 28/32 | 600 | Screen and dialog titles |
| `figure` | 22/26 | 600 | Per-row percent |
| `body-strong` | 15/20 | 600 | File names, setting labels |
| `body` | 15/22 | 400 | Paragraphs, field text |
| `label` | 13/16 | 600 | Section headers, chips, segments, buttons |
| `meta` | 12.5/16 | 500 | Row meta line |
| `micro` | 11/13 | 600 | Labels under icons only |

## Space, shape, targets

- Space: 2, 4, 8, 12, 16, 20, 24, 32, 48, 72.
- Radius: 6 code · 9 segment thumb · 12 file tile, track · 14 menus · 20 rows, cards · 28 sheets, bulk bar, dock · full for buttons, chips, switches, fields.
- Elevation: rows `0 0 0 1px ink/6%, 0 1px 2px ink/4%`; menus `0 0 0 1px ink/8%, 0 12px 32px ink/18%`; dark chrome `0 12px 32px ink/28%`; dialogs `0 24px 64px ink/25%`.
- Targets: Mac rows 72 high, row buttons 36, primary 44. iPhone everything 44 minimum, 8 apart.
- Icons: Tabler, 2 px outline; play and pause use the filled versions.

## Motion

| Curve | Value | For |
| --- | --- | --- |
| `ease.out` | `cubic-bezier(0.23, 1, 0.32, 1)` | Entering and leaving |
| `ease.in-out` | `cubic-bezier(0.77, 0, 0.175, 1)` | Moving on screen |
| `ease.drawer` | `cubic-bezier(0.32, 0.72, 0, 1)` | Sheets, drawer, swipe spring-back |
| `linear` | — | Progress and shimmer only |

Press 120 ms (scale 0.97) · menu 140 ms from the click point · new row 240 ms · row changes section 280 ms · drawer 320 ms · sheet 380 ms · toast 400 ms · finished flash 1.4 s.

**Never animated:** switching tabs, filters or sort; keyboard shortcuts; time left, speed and percent; changes to more than 3 rows at once; typing. **Reduced motion:** movement becomes a 150 ms fade; shimmer becomes static.

## Gestures (iPhone)

| Gesture | Does | Thresholds |
| --- | --- | --- |
| Swipe right | Hidden action: Later (downloading, paused, failed), Next (queued), Folder (finished) | Opens to 84 px; runs past 55 % of width or a flick > 0.6 px/ms past 30 % |
| Swipe left | Delete (asks about the file) | Same |
| Long-press | Action sheet: Select, Pause, To back, Link, Folder | 500 ms |
| Drag sheet down | Dismiss | 30 % of height or flick > 0.11 px/ms; dragging up resists (offset^0.7) |

A swipe action never repeats a button already on the row. Every swipe action is also in the long-press sheet.

## Download states

| State | Looks like | Row button | Swipe right | Swipe left |
| --- | --- | --- | --- | --- |
| Downloading | Fill in kind colour, speed and time left | Pause | Later | Delete |
| Paused | Striped fill, percent | Resume | Later | Delete |
| Failed | Striped, reason and next step in danger | Retry | Later | Delete |
| Queued | Position, size, site, drag handle | Start now | Next | Delete |
| Reading link | Skeleton with shimmer | — | — | Cancel |
| Finished | Size and when; flashes accent once | Open | Folder | Delete |

## Words and numbers

- Time left: `5 min`, `about 2 h`, `under a minute`. Finish time: `14:08`.
- Size: `3.9 / 5.7 GB`, `412 MB`. Speed: `20 MB/s`.
- Finished: `Today 14:02`, `Yesterday 18:40`, `Tue 21:10`, `28 Nov`.
- File names are middle-truncated so the extension stays visible.

## Mac and iPhone

| | Mac | iPhone |
| --- | --- | --- |
| Settings | Drawer from the right | Sheet, opened from the dock |
| Row actions | Hover checkbox, right-click menu | Long-press sheet, swipes |
| Select | ⌘-click, shift-click, ⌘A | Long-press → Select |
| Selection bar | Floating at the bottom | Replaces the dock |
| Outside the app | Menu bar icon and panel, notifications | Live Activity, widgets, Control Center, notifications |

## Brand

The mascot is a dark pixel octopus wearing Kambiz's goggles as a pair, with a lime ▼ in each lens: the eight arms are parallel downloads. It sits on lime in the app icon and becomes a one-colour template in the menu bar. Inside the app it appears once, left of the big time, with the name above the number. Monochrome themes turn it grey.

# BodoDownload — Flow design system

BodoDownload ships one Slint interface on macOS, Windows, Linux, Android and iOS. Flow supplies the components, layout metrics, themes and motion. The browser preview uses Svelte.

| File | What it is |
| --- | --- |
| [`tokens.json`](tokens.json) | Shared type, space, radius, elevation, easing, durations, gesture thresholds and 19 themes. |
| [`brand/`](brand) | App icon (octopus on lime), themed in-app layers, full mascot and a template icon for the menu bar and tray. |

## Native Flow

[Flow](flow/index.slint) is a Slint component library. The [build script](../crates/slint-app/build.rs) registers one public entry point using [Slint library paths](https://docs.rs/slint-build/1.19.1/slint_build/struct.CompilerConfiguration.html#method.with_library_paths). Import controls and design tokens from `"@flow"`. Screens supply content, state and callbacks. The library has no dependency on the download engine or `Session`.

After [setting up the native build](../crates/slint-app/README.md#run-locally), choose a preview from the repository root. Both use the shipping controls and run without downloads or device networking. The `gallery` Cargo feature keeps both windows out of packaged builds.

| Command | What to inspect |
| --- | --- |
| `pnpm gallery:flow` | [Flow component catalog](catalog/catalog.slint). Edit a long label, tab through the time fields, disable primary actions, cycle through themes and resize to phone width. The catalog imports only `@flow` and keeps all state in the window. |
| `pnpm gallery:slint` | [Application gallery](../crates/slint-app/ui/gallery.slint). Try a completed file's actions, download options and real settings sheets with in-memory settings. |

[Flow usage examples](flow/README.md) show where to put layout rules and how to check a new variant.

| Where | Responsibility |
| --- | --- |
| [resources.py](../crates/slint-app/resources.py) | Generates `flow.slint` and Rust list metrics from `tokens.json` in Cargo's output directory. The native section extends the shared scales. |
| [controls](flow/controls.slint) | Labels, glyphs, checkboxes, action groups, text fields, filenames and form rows. |
| [settings](flow/settings.slint) | Groups, navigation rows, choices, dividers and inline editing. [App wrappers](../crates/slint-app/ui/settings-controls.slint) supply titles and open the chosen setting. |
| [dialog](flow/dialog.slint) | Cancel and primary buttons adapt to available width, including compact and destructive actions. |
| [window](flow/window.slint) and [interaction](flow/interaction.slint) | Window typography, theme transitions, keyboard feedback and tooltip placement. |
| [motion](flow/motion.slint) | Sheet and bar transitions, expanding content, scrolling and reduced motion. |
| [download-form.slint](../crates/slint-app/ui/download-form.slint) | Labeled inputs, preview, destination and options for both download entry points. |
| [transfer-controls.slint](../crates/slint-app/ui/transfer-controls.slint) | Shared file selection and action layout in Downloads and Ready. |
| [gallery.slint](../crates/slint-app/ui/gallery.slint) | Live examples of those components with the app's themes and settings sheets. |

### Choosing a control

| Need | Use | Layout contract |
| --- | --- | --- |
| An icon button or related actions | `Action`, `Pill`, `ActionGroup` | Provide a label or caption. The group owns spacing and end padding. Let it measure visible buttons. |
| A custom click target | `ClickArea` | Enabled actions show a pointing hand. Keep the text cursor for editors, the grab cursor for sheet handles and the arrow on empty space. |
| Search or a link with actions | `IconField` with `FieldAction` children | The leading glyph and trailing group reserve the editable area. Buttons of different sizes share a center line. |
| A labeled input with a sibling button | `FormRow`, `Field` | The text field takes the remaining width after the button and gap. Use `InputRow` for an unlabeled layout. |
| A short value between dividers | `InlineRow`, `TimeInput` | The row leaves space above and below a full touch target. The placeholder sets the field width even while typing. |
| A setting or a list of options | `SettingsGroup`, `NavigationRow`, `ChoiceList`, `Choice` | The opener owns focus restoration. Selection and dividers follow the shared row. |
| A dialog footer | `DialogActions` | Provide the primary caption and callbacks. Use the compact or destructive variants where appropriate. |
| A window, sheet or animated message | `FlowWindow`, `SheetLayer`, `RisingBar` | Reuse shared keyboard, motion and timing behavior. Keep the outgoing content until the transition finishes. |

```slint
import { FormRow, Field, Action, Icons, Size } from "@flow";

component LinkEditor inherits FormRow {
    title: "Download URL";
    url := Field { hint: "Paste links"; min-width: 0px; horizontal-stretch: 1; }
    Action {
        icon: Icons.clipboard; label: "Paste link"; height: Size.touch;
        clicked => { url.paste-link(); }
    }
}
```

### Adding a control

Use the existing component first. Keep padding, internal spacing, typography, selection and focus treatment inside it. Place related controls in a layout. Give short values an intrinsic width and reserve the full touch height. For example, the time editor measures its widest complete placeholder and keeps that width while the user types. Stretch fields meant to consume a remaining line, such as a URL.

Use `Space` for gaps and padding, `Size` for hit areas, `IconSize` for glyphs, `Radius` for corners and `TypeScale`, `Weight`, `Tracking` and `Face` for text. Use theme roles on `Flow.t` for color. Fixed overlays and QR paper use `Paint`. Local geometry such as viewport bounds, drawing coordinates and drag math stays with its owner. Queue projection, drag selection and rendered rows share the generated list metrics.

### Reviewing changes

Run `pnpm lint` for the full source checks. `pnpm lint:flow` checks [native layout and import rules](../scripts/design/slint.mjs), design literals, generated assets and [theme contrast](../scripts/design/themes.mjs). The [Slint source check](../scripts/design/slint-symbols.mjs) follows component inheritance through sibling imports, aliases and re-exports. A derived field still belongs to the same layout contract. For normal text the threshold is [4.5 to 1](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html). The test covers ink, muted and error text on the base wall, gradient stops, surfaces and sheets, plus text on accent fills. It composites transparent surfaces over each tested backdrop. Check artwork and animated or overlapping layers visually.

`pnpm lint:web` runs [ESLint](../eslint.config.mjs) on the preview, browser extension, Vite configuration, build scripts and native examples written in JavaScript. It checks shared imports, typed promises, browser and Node globals, and Svelte controls. The marketing site is a separate workspace.

`pnpm check` runs both linters, the [rule tests](../scripts/design) and Svelte checks with zero warnings allowed. `pnpm build` rechecks Flow before building the web assets. Run the native suite from the repository root.

```sh
cargo test --manifest-path crates/slint-app/Cargo.toml --features production,gallery --locked
```

[Visual tests](../crates/slint-app/tests/visual.rs) use the software renderer, bundled fonts, sample data and a controlled clock on Linux, Windows and macOS. Phone sizes exercise the shared layout. These tests cannot measure OS keyboards, native pickers or GPU behavior. The [layout test](../crates/slint-app/tests/flow_layout.rs) measures text and action bounds at narrow widths and around the phone breakpoint. The schedule test measures the focused field against the divider. The file row test checks the gap between buttons and taps it to make sure no action fires.

Compare [reference PNGs](../crates/slint-app/tests/visual) with actual images and red difference maps in `crates/slint-app/target/visual-diff` or the failed job's artifact. A size change or more than 32 pixels with a channel difference over 8 fails. To accept a reviewed change locally, set `BODO_UPDATE_VISUALS=1` for the native test command above with `--test visual`, inspect every changed PNG and rerun with the variable unset. CI refuses to update the references.

## Browser preview

| Where | What |
| --- | --- |
| `scripts/design/tokens.mjs` | Generates `src/lib/design/tokens.css` (CSS custom properties) and `tokens.ts` (themes, durations, gestures) from `tokens.json`. `pnpm check` fails if they are stale. |
| `src/lib/design/base.css` | Fonts, derived colour roles, resets, focus, tooltip, form fields, setting rows. Loads first. |
| `src/lib/design/theme.ts` | Picks a theme (Auto/Light/Dark) and applies its roles at runtime. |
| `src/lib/ui/` | The components: Button, IconButton, Checkbox, Switch, Segmented, Stepper, Chip, Stat, Modal, Panel, ActionSheet, Menu, Toast, FloatingBar. Import them from `$lib/ui`. |
| `src/app/shell.css`, `src/features/*` | App layout and feature styles. A style with one owner lives in that component. |
| `gallery.html` | Every component, its main states and the motion tokens, on any theme. Run `pnpm dev` and open `/gallery.html`. Not part of the app build. |

Component rules:

- Styles are scoped to the component and use tokens: no raw colours or easing curves. `pnpm check` enforces this with `scripts/design/lint.mjs`.
- Variants and sizes are props rendered as `data-variant` / `data-size`, never classes, so page styles can't reach inside.
- A `class` passed to a component is for layout around it (margin, flex, position), never its look.
- Every icon-only control takes a `label`; it becomes the accessible name and the tooltip.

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
| `brand` | Tile and goggle highlights inside the app | `#c6f36d` | `#c6f36d` |
| `on-accent` | Text and icons on accent | `#111110` | `#111110` |
| `selection` | One overlay on a focused or newly completed row | 22% accent | 22% accent |
| `selection-secondary` | Metadata over the highlight | 96% ink with bg | 96% ink with bg |
| `danger` | Delete, failed | `#e5484d` | `#ff8a7a` |

- Accent marks exactly one thing per area. It is never decoration.
- CI checks the text and background combinations listed under [Reviewing changes](#reviewing-changes) across all themes.
- Downloads and Ready place one selection overlay over the row surface. The completion flash fades the same overlay and metadata together. Keep the filename in `ink`. CI checks both text roles at 256 fade levels against every wall stop and [renders the native rows](../crates/slint-app/tests/file_row.rs) on phone and desktop layouts.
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

The mascot is a dark pixel octopus wearing Kambiz's goggles. Its eight arms represent parallel downloads. The installed app icon stays lime and the menu bar uses a one-colour template.

Inside the app the tile and the ▼ in each lens share the animated `brand` colour. It follows `accent`. Flow lightens dark accents just enough to reach 3.5:1 against the octopus body and checks that fades between themes stay above 3:1. The same full-colour mascot sits above it in every theme, including monochrome. Run `pnpm tokens` after updating [app-icon.svg](brand/app-icon.svg) or the themes to regenerate the tile, mascot layer and [shared palette](brand/palette.json).

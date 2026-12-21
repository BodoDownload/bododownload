# BodoDownload

BodoDownload is ByBodo's download manager. Keep the visible workflow short: add a URL, see it in the queue, pause or resume it, and reveal the completed file. Use `pnpm` for frontend dependencies and commands.

## Where to work

- `crates/engine` owns HTTP, transfer scheduling, destination files, local checkpoints, and the download lifecycle. Keep it usable without Tauri.
- `crates/cli` owns the standalone terminal commands, output and control of the separate CLI queue. Use the engine for transfer logic. Run `pnpm test:feature cli` for parser and process tests.
- `crates/slint-app` owns the installed app, feature controllers, platform adapters and screens. Bind all entry points to typed actions. Keep eligibility in `src/queue/actions.rs` under that crate and recheck targets in dispatch. Display copy must never select an operation.
- `crates/lan` owns the device protocol. `crates/update-policy` owns shared update policy and staging. `src-tauri/src` starts Slint and integrates the installer. The previous host lives under `src-tauri/tests/compatibility`.
- `design/flow/index.slint` is the public [Flow UI library](design/README.md#native-flow) for all five installed apps. Import from `"@flow"`. Keep shared controls, layout rules, theme roles, focus and motion in the library. Pass data and callbacks from `crates/slint-app/ui`, where app state and navigation belong.
- `src` owns the Svelte browser preview. Reuse the shared design tokens and state labels.
- See the [feature map and dependency rules](docs/architecture.md#where-to-make-a-change). Run `pnpm lint:architecture` when changing packages or tests. Assign every new native integration test target to a feature in `scripts/architecture/features.mjs`. Use `pnpm test:feature queue` or substitute `links`, `schedule`, `settings` or `flow`.

## Interface changes

- Reuse the component that owns the whole row or group. Let it measure children and set internal spacing. Do not compensate for a sizing bug with a screen-specific offset, duplicate a control or edit generated files. Change the shared component or a named token and exercise all callers.
- Give actions accessible names, preserve focus and reduced motion, and check the narrowest phone and desktop layout. Add a regression case for the failing state, including hover, focus, or an intermediate animation frame when relevant.
- Run `pnpm check` for Flow, ESLint, rule tests and Svelte diagnostics. Keep warnings at zero. Fix the cause of a violation and test new rules with both passing and failing examples.
- Use `pnpm gallery:flow` for standalone native controls and `pnpm gallery:slint` for composed screens. Run `cargo test --manifest-path crates/slint-app/Cargo.toml --features production,gallery --locked`. Review actual, expected and difference images before accepting an intentional change. Never refresh baselines just to pass CI.

## Octopus artwork

Whenever the octopus appears on its own without a background tile, show the full mascot with all eight arms and their tips visible. Use `design/brand/octopus.svg` for colour and `design/brand/tray-icon.svg` for monochrome. Scale from these vectors proportionally and leave room for the entire silhouette. Reserve the cropped octopus for the app icon inside its tile.

## Verify

Cargo 1.97 or newer enforces zero compiler and manifest lint warnings in both workspaces through [the shared Cargo configuration](.cargo/config.toml). CI pins the toolchain and tests both failure cases with `node --test scripts/rust-warnings.test.mjs`. Fix unused dependencies, incorrect target selection and deprecated APIs at their source. Keep Android linker options in the target-specific flags.

Run `cargo test -p bododownload-engine`, `pnpm check`, and `pnpm build`. Exercise the normal native entry point when changing IPC, paths, or lifecycle. Use deterministic local HTTP fixtures for transfer correctness. Name the OS, filesystem, and fixture when recording a result. Compare timings and memory under the same profile.

Keep the persisted state and transfer details consistent across platforms. Put the necessary OS differences at the file picker, notification, and background-transfer boundaries.

## Commits and pull requests

**Push only to `development` while store approvals are outstanding.** Keep tester builds on that branch. Start from `origin/development` and use an explicit destination such as `git -c push.followTags=false push origin HEAD:refs/heads/development`. If the current checkout is on `main`, leave unrelated work intact and work on `development` in a repository-local worktree. Never push or merge to `main`, publish a production release, or trigger a store submission during this hold, including for site-only or CI changes.

Treat a pending, rejected, unknown or unavailable review status as a hold. Once all submitted apps are approved, verify the accumulated changes and promote them together in one coordinated update. A production override requires an explicit request from Farhan for that release. Never use Git force-push or change branch protection.

Only a deliberate push to `main` queues a production update. Once the guard in `docs/release.md` is installed on `main`, the six-hour retry can replay that exact push if reviews held it. It never promotes `development`. Until then the live workflow can publish any push to `main` immediately. Never use the manual `--force` override without the release-specific authorization above.

Keep unrelated local edits out of the commit. Use a pull request if Farhan asks for one or GitHub requires it. Website deployments use Cloudflare Pages separately.

Commit subjects that touch the app become the release's What's New on GitHub, Google Play and the App Store. Write them as what a user gets, and name no other platform in a change that ships everywhere. To word a release by hand, add bullets to `store/whats-new.md` in the same push (see `docs/release.md`).

Never include assistant attribution or co-authored-by trailers in commit messages, PR descriptions, code comments, file headers, or anywhere else.

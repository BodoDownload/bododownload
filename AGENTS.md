# BodoDownload

BodoDownload is ByBodo's download manager. Keep the visible workflow short: add a URL, see it in the queue, pause or resume it, and reveal the completed file. Use `pnpm` for frontend dependencies and commands.

## Where to work

- `crates/engine` owns HTTP, transfer scheduling, destination files, local checkpoints, and the download lifecycle. Keep it usable without Tauri.
- `src-tauri` owns the native window, folder display, and narrow command layer. Work in identifiers and metadata across that layer.
- `crates/slint-app/ui` owns the shared Slint UI on desktop, Android and iOS. Use the [Flow components and tokens](design/README.md#native-flow). Check changes in `pnpm gallery:slint` and run `cargo test --manifest-path crates/slint-app/Cargo.toml --features production,gallery --locked`. Inspect visual differences before updating reference images.
- `src` owns the Svelte browser preview. Reuse the shared design tokens and state labels.
- `docs/` describes the desktop and mobile contracts, target architecture, and interface. Check the alpha status before relying on a roadmap capability.

## Octopus artwork

Whenever the octopus appears on its own without a background tile, show the full mascot with all eight arms and their tips visible. Use `design/brand/octopus.svg` for colour and `design/brand/tray-icon.svg` for monochrome. Scale from these vectors proportionally and leave room for the entire silhouette. Reserve the cropped octopus for the app icon inside its tile.

## Verify

Run `cargo test -p bododownload-engine`, `pnpm check`, and `pnpm build`. Exercise the normal native entry point when changing IPC, paths, or lifecycle. Use deterministic local HTTP fixtures for transfer correctness. Name the OS, filesystem, and fixture when recording a result. Compare timings and memory under the same profile.

Keep the persisted state and transfer details consistent across platforms. Put the necessary OS differences at the file picker, notification, and background-transfer boundaries.

## Commits and pull requests

**Push only to `development` while store approvals are outstanding.** Keep tester builds on that branch. Start from `origin/development` and use an explicit destination such as `git -c push.followTags=false push origin HEAD:refs/heads/development`. If the current checkout is on `main`, leave unrelated work intact and work on `development` in a repository-local worktree. Never push or merge to `main`, publish a production release, or trigger a store submission during this hold, including for site-only or CI changes.

Treat a pending, rejected, unknown or unavailable review status as a hold. Once all submitted apps are approved, verify the accumulated changes and promote them together in one coordinated update. A production override requires an explicit request from Farhan for that release. Never use Git force-push or change branch protection.

Only a deliberate push to `main` queues a production update. Once the guard in `docs/release.md` is installed on `main`, the six-hour retry can replay that exact push if reviews held it. It never promotes `development`. Until then the live workflow can publish any push to `main` immediately. Never use the manual `--force` override without the release-specific authorization above.

Keep unrelated local edits out of the commit. Use a pull request if Farhan asks for one or GitHub requires it. Website deployments use Cloudflare Pages separately.

Commit subjects that touch the app become the release's What's New on GitHub, Google Play and the App Store. Write them as what a user gets, and name no other platform in a change that ships everywhere. To word a release by hand, add bullets to `store/whats-new.md` in the same push (see `docs/release.md`).

Never include assistant attribution or co-authored-by trailers in commit messages, PR descriptions, code comments, file headers, or anywhere else.

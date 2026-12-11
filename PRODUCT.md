# BodoDownload

<!-- impeccable:product-schema 1 -->

## Platform

web

The shared Svelte interface ships inside a Tauri app. Android and desktop use the Rust transfer engine. macOS, Windows, Linux, Android, and iOS are product targets. iOS still needs a platform implementation. Design navigation and file handoff around the OS and window size.

## Users

People who need to download direct links reliably, especially large files and transfers that take time. The product owner asked for a simpler version of the familiar Internet Download Manager workflow. Relative emphasis on occasional and heavy users remains a research question.

## Product Purpose

Help people add a link, see what is happening, resume when possible, and find the finished file. Keep the main screen short and keep technical details available when they help.

## Positioning

A local ByBodo download manager with validator-aware parallel HTTP transfers, bounded memory use, durable checkpoints, and a shared design across devices.

## Operating Context

People start work from a link and may return after a network interruption, app restart, or background transfer. Long downloads make progress and recovery decisions consequential. A phone needs thumb access, a desktop needs keyboard access, and a tablet needs a layout that uses the available window.

## Capabilities and Constraints

The current alpha accepts HTTP and HTTPS. It can pause, resume, retry, cancel, and inspect transfers. Desktop selects a destination and reveals the finished file. Android writes to app storage and lets people export a finished file with the system picker. Background and file access rules vary by OS. New surfaces must distinguish shipping behavior from design proposals.

## Brand Commitments

ByBodo Inc. owns BodoDownload. Preserve its name, design a mature product identity, and use BodoBazi and BodoVPN as references for interaction quality. On phones, use a dedicated mobile layout and a bottom dock for primary navigation. Internet Download Manager informs the workflow. Mister Download Manager is the performance reference.

## Evidence on Hand

The repository holds the current mobile and desktop alpha and its [architecture](docs/architecture.md), [interface design](docs/interface.md), and [performance measurements](docs/performance.md). The user tested the first phone version and asked for better touch design and a more mature visual identity. The performance numbers are local benchmark results.

## Product Principles

- Make Add URL, the current transfer state, and its next action easy to find.
- Keep the path from a link to a local file short.
- Surface actual progress, what can be recovered, and where a file lives.
- Keep desktop and mobile controls familiar to their platform.
- Put infrequent controls in details and settings.

## Accessibility & Inclusion

Use named controls, visible keyboard focus, scalable type, visible text for every transfer state, and reduced-motion behavior. Preserve room for English and Persian and design for right-to-left layouts.

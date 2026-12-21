# Browser handoff

A browser download stays in Chrome until the app accepts it or the person cancels. Manual menu offers have no paused Chrome download. Both use the same native messaging port.

## Where a change belongs

| Concern | Owner |
| --- | --- |
| Which downloads and links qualify, which filename to suggest | [offers.mjs](../browser/chrome/offers.mjs) |
| Pause and resume, cancellation, hold recovery, context menu registration | [handoff.mjs](../browser/chrome/handoff.mjs) |
| Native message fields, port lifetime, allowed replies | [native.mjs](../browser/chrome/native.mjs) |
| Frame limits, input validation, legacy deadlines, typed delivery outcomes | [protocol.rs](../crates/slint-app/src/browser_host/protocol.rs) |
| Trusted origins, private offer files, process launch and liveness | [browser_host.rs](../crates/slint-app/src/browser_host.rs) |
| Queue admission and acknowledgement | [incoming.rs](../crates/slint-app/src/incoming.rs) |
| Visible offer window and user decisions | [offer.rs](../crates/slint-app/src/offer.rs) |

## Compatibility

Use [native-messages.json](../browser/chrome/test/native-messages.json) as shared examples. Each port carries one request and one reply. Chromium frames JSON with a native-endian 32-bit byte count. The host accepts at most 64 KiB per frame.

- A probe expects `ready`. The popup stops waiting after ten seconds.
- New offers set `untilDecided` to true. They stay open until a decision or disconnect. A filename listener can release the proposed name while the download remains paused.
- A captured offer from an older extension may omit `untilDecided`. The host limits it to 13 seconds or the requested earlier deadline. An older manual offer has ten minutes. Missing `captured` means manual.
- A captured download is discarded in Chrome on `accepted` or `cancelled`. Chrome keeps responsibility on `declined`, `unavailable`, unexpected replies or disconnect. Respect a pause the person has since taken over.

## Verifying a change

Add a fixture before changing a field. Keep prior examples for installed versions. Use synthetic URLs and filenames. The JS tests drive the registered listeners and check the browser's final decision. The Rust tests decode the same requests with a fixed clock and check framed replies without starting a GUI.

```sh
node --test browser/chrome/test/handoff.test.mjs scripts/dev-extension.test.mjs
cargo test --manifest-path crates/slint-app/Cargo.toml --locked --features production,gallery browser_host
cargo test --manifest-path crates/slint-app/Cargo.toml --locked --features production,gallery incoming::desktop
```

The desktop bundle includes top-level extension modules. The extension ZIP omits the test directory. The [release workflow](release.md) builds the bundled and store variants with separate extension IDs.

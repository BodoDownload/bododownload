# Windows queue

The Windows installer includes two views of the same engine. In Settings, turn on **Use the native Windows queue** and restart, or launch the installed app with `--native` for one session. Launch with `--full-app` to open the original interface. A separate test binary is described below.

The queue and Ready tab use a Win32 window, Rust drawing code, a Windows edit control and the app's existing Geist fonts, icons and theme tokens. Click the logo or press Ctrl+Shift+F for the full interface. Settings, New download, file details and browser offers open the existing WebView panels on demand. Settings and details return to the native window when dismissed. The app owns the shared queue, browser host, receiver, notifications and updater. The native window stops its progress timer while idle, hidden or minimized.

| Action | Control |
| --- | --- |
| Paste a link | Ctrl+L, paste and press Enter |
| Choose a folder or paired device | Ctrl+N or the dots by the link |
| Pause or resume | Use the row action or the top bar for all transfers |
| Select transfers | Click file tiles or press Ctrl+A outside the field |
| Cancel a transfer | Right-click the row or use Delete on a focused transfer and confirm |
| Find a finished file | Ctrl+F, search by name, site or directory, then click the folder |
| Settings | Ctrl+, |
| Navigate | Tab, Shift+Tab, Space, Enter and Escape |

## Scope

This is an opt-in Windows view. The original interface remains available for screen readers, full file management, settings and pairing. Drawn buttons do not yet expose a complete Windows UI Automation tree. Gradient themes use the token colors and translucent surfaces without backdrop blur. Font fallback depends on the Windows language packs installed. Rendering and font hinting can differ between Windows and WebView2.

## Development

Run `cargo test --locked -p bododownload-native` to check the shared controller, projection, drawing geometry, themes and hit regions. For an independent renderer benchmark use `cargo run --locked --release -p bododownload-native` with MSVC on Windows. This harness keeps its own state in Local AppData under `com.bybodo.bododownload.native` and writes files to Downloads. Use the installed app for integration tests. Only the installed app provides the full panels and platform services.

To regenerate the checked-in resources, run `pnpm install --frozen-lockfile` followed by `python3 crates/windows-native/generate_assets.py` from the repository root. The script lists the Python packages and builds the vector exporter in a temporary directory. The font and Tabler licenses are in `src/draw_assets`.

# BodoDownload for Win32

This experimental Windows client opens a single native window and calls the Rust transfer engine directly. It uses Windows edit, button and list controls, GDI drawing and the existing icon. No second process or webview is required. The window refreshes progress during transfers and stops its timer when idle.

Build on Windows with the MSVC Rust toolchain.

```powershell
cargo run --locked --release -p bododownload-native
```

Use Ctrl+L to focus the link field and press Enter to add a file. Tab between controls. Select a row and press Enter or double-click it to pause, resume, retry or reveal the completed file in Explorer. Delete asks before canceling a download. Closing the window pauses transfers. Reopen the app to resume a paused file.

The queue lives in the Windows Local AppData folder under `com.bybodo.bododownload.native`. It is separate from the installed app’s queue. Both clients write to the Windows Downloads folder. Use public URLs for testing because the queue stores the source links. Avoid downloading the same file in both clients at once.

The signed installer still ships the Tauri app. This client has no browser host, device pairing, updater, themed settings or queue management beyond the basic actions above. Keep this build out of the public update channel until the remaining workflows, accessibility, migration and distribution have been tested.

## Verification

`cargo test --locked -p bododownload-native` exercises the controller against local HTTP fixtures, including validated resume, failure and shutdown. On Windows also test the real executable with a paced file, pause at partial progress, resume, verify the file hash and use Show in folder. Exercise the taskbar work area, keyboard controls and different DPI settings. Check the process tree while the app is open. Compare a resident app with another resident app, including launchers and renderer processes, and record the compiler target and guest architecture.

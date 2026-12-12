; Remove the browser connector the app registers at start (src-tauri/src/desktop/browsers.rs).
!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey HKCU "Software\Google\Chrome\NativeMessagingHosts\com.bybodo.bododownload"
  DeleteRegKey HKCU "Software\Chromium\NativeMessagingHosts\com.bybodo.bododownload"
  DeleteRegKey HKCU "Software\Microsoft\Edge\NativeMessagingHosts\com.bybodo.bododownload"
  DeleteRegKey HKCU "Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\com.bybodo.bododownload"
  DeleteRegKey HKCU "Software\Vivaldi\NativeMessagingHosts\com.bybodo.bododownload"
  Delete "$LOCALAPPDATA\BodoDownload\NativeMessagingHosts\com.bybodo.bododownload.json"
  RMDir "$LOCALAPPDATA\BodoDownload\NativeMessagingHosts"
  RMDir "$LOCALAPPDATA\BodoDownload"
!macroend

; An update must not leave the old app running: closing the window only hides it in the tray, and
; a running copy keeps receiving the browser's downloads with the old code. Quit it first.
!macro NSIS_HOOK_PREINSTALL
  nsExec::Exec 'taskkill /F /T /IM bododownload.exe'
  Pop $0
  Sleep 500
!macroend

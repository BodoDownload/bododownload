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

; Remove the browser connector the app registers at start (crates/slint-app/src/desktop/browsers.rs).
!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey HKCU "Software\Google\Chrome\NativeMessagingHosts\com.bybodo.bododownload"
  DeleteRegKey HKCU "Software\Chromium\NativeMessagingHosts\com.bybodo.bododownload"
  DeleteRegKey HKCU "Software\Microsoft\Edge\NativeMessagingHosts\com.bybodo.bododownload"
  DeleteRegKey HKCU "Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\com.bybodo.bododownload"
  DeleteRegKey HKCU "Software\Vivaldi\NativeMessagingHosts\com.bybodo.bododownload"
  Delete /REBOOTOK "$INSTDIR\bododownload.old.exe"
  Delete "$LOCALAPPDATA\BodoDownload\NativeMessagingHosts\com.bybodo.bododownload.json"
  RMDir "$LOCALAPPDATA\BodoDownload\NativeMessagingHosts"
  RMDir "$LOCALAPPDATA\BodoDownload"
!macroend

; Preserve the existing manual install flow. Silent updates use the shared
; profile guard below instead of terminating a running download manager.
!macro BODO_MANUAL_PREINSTALL
  nsExec::Exec 'taskkill /F /T /IM bododownload.exe'
  Pop $0
  Sleep 500
  ; Chrome starts the app again for the next download, which can lock the file before it is
  ; copied, and the copy then keeps the old app without a word. Windows lets a running program's
  ; file be renamed, so move the old one aside: the new file always lands.
  Delete "$INSTDIR\bododownload.old.exe"
  Rename "$INSTDIR\bododownload.exe" "$INSTDIR\bododownload.old.exe"
!macroend

!macro BODO_MANUAL_POSTINSTALL
  nsExec::Exec 'taskkill /F /T /IM bododownload.old.exe'
  Pop $0
  Sleep 300
  Delete /REBOOTOK "$INSTDIR\bododownload.old.exe"
!macroend

!include "${TAURIDIR}\windows\silent-update.nsh"

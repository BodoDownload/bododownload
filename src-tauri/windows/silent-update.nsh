; Slint opens this profile's instance.lock for the entire session. Hold it
; exclusively through the copy so a simultaneous launch cannot start a queue.
; Tauri's default silent install would force-close users of the executable.
Var BodoUpdateLock
Var BodoUpdateRetries
Var BodoUpdateResult
Var BodoUpdateRestart

; The launcher already exited to let setup replace it. The template honors /R
; only after a successful install, so a deferred restart opens the app here.
!macro BODO_DEFER_UPDATE
  ; Nothing was installed. Let the app stage this version again.
  Delete "$LOCALAPPDATA\${BUNDLEID}\updates\attempted"
  ${If} $BodoUpdateLock != ""
    ; The reopened app has to own instance.lock.
    System::Call 'kernel32::CloseHandle(p $BodoUpdateLock)'
    StrCpy $BodoUpdateLock ""
  ${EndIf}
  ${GetOptions} $CMDLINE "/R" $BodoUpdateRestart
  ${IfNot} ${Errors}
    nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" "--skip-update"
  ${EndIf}
  SetErrorLevel 1618
  Abort
!macroend

!macro NSIS_HOOK_PREINSTALL
  ${If} $UpdateMode = 1
  ${AndIf} ${Silent}
    ; The launcher exits after starting setup. Give its open file
    ; handles time to close, then defer the update if anyone is still active.
    StrCpy $BodoUpdateRetries 30
    StrCpy $0 "$LOCALAPPDATA\${BUNDLEID}\instance.lock"
    BodoTakeUpdateLock:
      ; GENERIC_READ, exclusive sharing, OPEN_EXISTING
      System::Call 'kernel32::CreateFileW(w r0, i 0x80000000, i 0, p 0, i 3, i 0x80, p 0) p .r1'
      ${If} $1 = -1
        IntOp $BodoUpdateRetries $BodoUpdateRetries - 1
        ${If} $BodoUpdateRetries = 0
          !insertmacro BODO_DEFER_UPDATE
        ${EndIf}
        Sleep 100
        Goto BodoTakeUpdateLock
      ${EndIf}
    StrCpy $BodoUpdateLock $1

    ; The old process can release instance.lock before Windows unmaps its
    ; image. A browser helper can also be using it. Keep the lock and query
    ; fresh sessions so stopped processes don't count. Never call RmShutdown.
    StrCpy $BodoUpdateRetries 15
    BodoCheckUpdateImage:
      !insertmacro RestartManager_StartSession $RestartManagerSession
      ${If} $RestartManagerSession == ""
        !insertmacro BODO_DEFER_UPDATE
      ${EndIf}
      !insertmacro RestartManager_RegisterFile $RestartManagerSession "$INSTDIR\${MAINBINARYNAME}.exe"
      ${If} $0 == 0
        ; With zero result slots, ERROR_MORE_DATA (234) means still in use.
        System::Call 'RSTRTMGR::RmGetList(i $RestartManagerSession, *i .r1, *i 0, p 0, *i .r3) i .r0'
      ${EndIf}
      StrCpy $BodoUpdateResult $0
      !insertmacro RestartManager_EndSession $RestartManagerSession
      IntOp $BodoUpdateRetries $BodoUpdateRetries - 1
      ${If} $BodoUpdateResult == 234
      ${AndIf} $BodoUpdateRetries > 0
        Sleep 200
        Goto BodoCheckUpdateImage
      ${EndIf}
    ${If} $BodoUpdateResult != 0
      !insertmacro BODO_DEFER_UPDATE
    ${EndIf}
  ${Else}
    !ifmacrodef BODO_MANUAL_PREINSTALL
      !insertmacro BODO_MANUAL_PREINSTALL
    !endif
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ${If} $BodoUpdateLock != ""
    ; Release before the launcher's /R. Aborted installers release
    ; the handle automatically on process exit.
    System::Call 'kernel32::CloseHandle(p $BodoUpdateLock)'
  ${Else}
    !ifmacrodef BODO_MANUAL_POSTINSTALL
      !insertmacro BODO_MANUAL_POSTINSTALL
    !endif
  ${EndIf}
!macroend

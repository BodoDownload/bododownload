; Slint opens this profile's instance.lock for the entire session. Hold it
; exclusively through the copy so a simultaneous launch cannot start a queue.
; Tauri's default silent install would force-close users of the executable.
Var BodoUpdateLock
Var BodoUpdateRetries
Var BodoUpdateResult

!macro NSIS_HOOK_PREINSTALL
  ${If} $UpdateMode = 1
  ${AndIf} ${Silent}
    ; The stable launcher exits after starting setup. Give its open file
    ; handles time to close, then defer the update if anyone is still active.
    StrCpy $BodoUpdateRetries 30
    StrCpy $0 "$LOCALAPPDATA\${BUNDLEID}\instance.lock"
    BodoTakeUpdateLock:
      ; GENERIC_READ, exclusive sharing, OPEN_EXISTING
      System::Call 'kernel32::CreateFileW(w r0, i 0x80000000, i 0, p 0, i 3, i 0x80, p 0) p .r1'
      ${If} $1 = -1
        IntOp $BodoUpdateRetries $BodoUpdateRetries - 1
        ${If} $BodoUpdateRetries = 0
          SetErrorLevel 1618
          Abort
        ${EndIf}
        Sleep 100
        Goto BodoTakeUpdateLock
      ${EndIf}
    StrCpy $BodoUpdateLock $1

    ; Check for other users of the file (including a browser helper that
    ; doesn't own the profile). Never call RmShutdown from this hook.
    !insertmacro RestartManager_StartSession $RestartManagerSession
    ${If} $RestartManagerSession == ""
      SetErrorLevel 1618
      Abort
    ${EndIf}
    !insertmacro RestartManager_RegisterFile $RestartManagerSession "$INSTDIR\${MAINBINARYNAME}.exe"
    ${If} $0 = 0
      System::Call 'RSTRTMGR::RmGetList(p $RestartManagerSession, *i .r1, *i .r2, p 0, *i .r3) i .r0'
    ${EndIf}
    StrCpy $BodoUpdateResult $0
    !insertmacro RestartManager_EndSession $RestartManagerSession
    ${If} $BodoUpdateResult != 0
      SetErrorLevel 1618
      Abort
    ${EndIf}
  ${Else}
    !ifmacrodef BODO_MANUAL_PREINSTALL
      !insertmacro BODO_MANUAL_PREINSTALL
    !endif
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ${If} $BodoUpdateLock != ""
    ; Release before the stable launcher's /R. Aborted installers release
    ; the handle automatically on process exit.
    System::Call 'kernel32::CloseHandle(p $BodoUpdateLock)'
  ${Else}
    !ifmacrodef BODO_MANUAL_POSTINSTALL
      !insertmacro BODO_MANUAL_POSTINSTALL
    !endif
  ${EndIf}
!macroend

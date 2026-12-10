; Seek installer hooks (included by Tauri's NSIS template).

!define SEEK_RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define SEEK_KEY "Software\Seek"

!macro NSIS_HOOK_POSTINSTALL
  ; Start Seek hidden at login so the hotkey works right away, unless the user
  ; switched "Start with Windows" off in Seek's Settings (remembered in HKCU\Software\Seek).
  Push $0
  ClearErrors
  ReadRegDWORD $0 HKCU "${SEEK_KEY}" "AutostartOff"
  ${If} $0 != 1
    WriteRegStr HKCU "${SEEK_RUN_KEY}" "Seek" '"$INSTDIR\${MAINBINARYNAME}.exe" --hidden'
  ${EndIf}
  Pop $0
  ; Seek 0.1.0 kept its index cache in the install folder; it now lives in %LOCALAPPDATA%\SeekIndex.
  Delete "$INSTDIR\index.bin"
  Delete "$INSTDIR\index.bin.tmp"
  Delete "$INSTDIR\content.bin"
  Delete "$INSTDIR\content.bin.tmp"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegValue HKCU "${SEEK_RUN_KEY}" "Seek"
  ; "Delete the application data" checkbox: also remove settings, history, index caches
  ; and the remembered start-up choice.
  ${If} $DeleteAppDataCheckboxState = 1
    RMDir /r "$APPDATA\Seek"
    RMDir /r "$LOCALAPPDATA\SeekIndex"
    DeleteRegKey HKCU "${SEEK_KEY}"
  ${EndIf}
!macroend

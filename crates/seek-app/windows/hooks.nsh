; Seek installer hooks (included by Tauri's NSIS template).

!define SEEK_RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

!macro NSIS_HOOK_POSTINSTALL
  ; Start Seek hidden at login so the hotkey works right away.
  ; Users can switch this off in Task Manager > Startup apps.
  WriteRegStr HKCU "${SEEK_RUN_KEY}" "Seek" '"$INSTDIR\${MAINBINARYNAME}.exe" --hidden'
  ; Seek 0.1.0 kept its index cache in the install folder; it now lives in %LOCALAPPDATA%\SeekIndex.
  Delete "$INSTDIR\index.bin"
  Delete "$INSTDIR\index.bin.tmp"
  Delete "$INSTDIR\content.bin"
  Delete "$INSTDIR\content.bin.tmp"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegValue HKCU "${SEEK_RUN_KEY}" "Seek"
  ; "Delete the application data" checkbox: also remove settings, history and index caches.
  ${If} $DeleteAppDataCheckboxState = 1
    RMDir /r "$APPDATA\Seek"
    RMDir /r "$LOCALAPPDATA\SeekIndex"
  ${EndIf}
!macroend

; Seek installer hooks (included by Tauri's NSIS template).

!define SEEK_RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

; Start Seek hidden at login so the hotkey works right away.
; Users can switch this off in Task Manager > Startup apps.
!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr HKCU "${SEEK_RUN_KEY}" "Seek" '"$INSTDIR\${MAINBINARYNAME}.exe" --hidden'
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegValue HKCU "${SEEK_RUN_KEY}" "Seek"
  ; "Delete the application data" checkbox: also remove settings, history and index caches.
  ${If} $DeleteAppDataCheckboxState = 1
    RMDir /r "$APPDATA\Seek"
    RMDir /r "$LOCALAPPDATA\Seek"
  ${EndIf}
!macroend

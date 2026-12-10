; Seek installer hooks (included by Tauri's NSIS template).

!define SEEK_RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define SEEK_KEY "Software\Seek"
;
; ── Smart upgrade ────────────────────────────────────────────────────────────
; Running a newer (or the same) Seek installer over an existing install upgrades it
; in place: no "uninstall first?" page, no folder or Start-menu pages, Seek is closed
; without asking and started again afterwards. Settings, history, the index and the
; start-up choice are kept; no shortcuts are added or removed.
;
; How: Tauri's template already has this path for its auto-updater (`/P` passive +
; `/UPDATE`). MUI calls the function below from .onGUIInit, before the first page, and
; it switches that path on when it finds an older or equal version. A newer installed
; version (a downgrade) still gets the normal pages. The function itself is defined in
; NSIS_HOOK_PREFINISHPAGE, the only hook placed after the template's `Var` lines.
!define MUI_CUSTOMFUNCTION_GUIINIT SeekDetectUpgrade

!macro NSIS_HOOK_PREFINISHPAGE
  Var SeekUpgrade
  Var SeekOldVersion

  Function SeekDetectUpgrade
    StrCpy $SeekUpgrade 0
    ${If} ${Silent}
    ${OrIf} $PassiveMode = 1
    ${OrIf} $UpdateMode = 1
      Return ; started with flags: keep what the caller asked for
    ${EndIf}
    ReadRegStr $SeekOldVersion SHCTX "${UNINSTKEY}" "DisplayVersion"
    ${If} $SeekOldVersion == ""
    ${OrIfNot} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
      Return ; not installed (or install folder gone): normal first install
    ${EndIf}
    nsis_tauri_utils::SemverCompare "${VERSION}" $SeekOldVersion
    Pop $0
    ${If} $0 = 1 ; this installer is newer (the same version gets the normal repair/reinstall pages)
      StrCpy $SeekUpgrade 1
      StrCpy $PassiveMode 1
      StrCpy $UpdateMode 1
    ${EndIf}
  FunctionEnd
!macroend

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
  ; After an in-place upgrade, start the new version in the tray (the installer
  ; closed the old one); the hotkey summons it as before.
  ${If} $SeekUpgrade = 1
    nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" "--hidden"
  ${EndIf}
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

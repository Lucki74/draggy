; Double-clicking a newer installer installs over the old version: the welcome page's Next borrows passive mode, so
; Tauri's page offering to uninstall first and the folder page are skipped. Installing gives it back.
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE DraggyInstallOver
Var DraggyInstallOver

; Runs before Tauri copies files. Closes a running app and removes the Electron build, leaving %APPDATA%\Draggy alone.
; The Electron installer put its build in LOCALAPPDATA\Programs (per user) or Program Files (per machine).
!macro NSIS_HOOK_PREINSTALL
  ${IfThen} $DraggyInstallOver = 1 ${|} StrCpy $PassiveMode 0 ${|}
  nsExec::ExecToLog 'taskkill /F /IM Draggy.exe /T'
  IfFileExists "$LOCALAPPDATA\Programs\Draggy\Uninstall Draggy.exe" 0 +2
  ExecWait '"$LOCALAPPDATA\Programs\Draggy\Uninstall Draggy.exe" /S _?=$LOCALAPPDATA\Programs\Draggy'
  IfFileExists "$PROGRAMFILES64\Draggy\Uninstall Draggy.exe" 0 +2
  ExecWait '"$PROGRAMFILES64\Draggy\Uninstall Draggy.exe" /S _?=$PROGRAMFILES64\Draggy'
!macroend

; Defined here because a hook file is read before Tauri defines VERSION, UNINSTKEY and its variables.
; A WiX install, an unknown version, the same version or a downgrade still get Tauri's page.
!macro NSIS_HOOK_PREFINISHPAGE
  Function DraggyInstallOver
    Call FindWixInstall
    ReadRegStr $0 SHCTX "${UNINSTKEY}" "DisplayVersion"
    ${If} $WixSearchResult == ""
    ${AndIf} $0 != ""
      nsis_tauri_utils::SemverCompare "${VERSION}" $0
      Pop $0
      ${If} $0 = 1
        StrCpy $DraggyInstallOver 1
        StrCpy $PassiveMode 1
      ${EndIf}
    ${EndIf}
  FunctionEnd
!macroend

; Tauri's "Delete the application data" box removes folders named after the bundle id, which Draggy never uses.
; Everything Draggy writes, the WebView2 profile included, is in %APPDATA%\Draggy. Updates (/UPDATE) keep it.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    RMDir /r "$APPDATA\Draggy"
  ${EndIf}
!macroend

; The command sandbox needs WSL, which only an administrator can install. A first install asks once; updates (/UPDATE),
; silent (/S) and passive (/P) installs never ask, so they stay silent. Without WSL the app says how to install it.
!macro NSIS_HOOK_POSTINSTALL
  ${If} $UpdateMode <> 1
  ${AndIf} $PassiveMode <> 1
  ${AndIfNot} ${Silent}
    !insertmacro DRAGGY_SETUP_WSL "$PROGRAMFILES64\WSL" "$WINDIR\System32" "$APPDATA\Draggy"
  ${EndIf}
!macroend

; WSL 3 puts wslc.exe in WSL_DIR. That file decides, not wsl.exe's exit code: it exits 0 when it did nothing.
; Takes the folders as arguments so a test can stand in for WSL. Uses $0 and $1.
!macro DRAGGY_SETUP_WSL WSL_DIR SYSTEM_DIR DATA_DIR
  ${IfNot} ${FileExists} "${WSL_DIR}\wslc.exe"
    StrCpy $0 "--install --no-distribution"
    ${IfThen} ${FileExists} "${WSL_DIR}\wsl.exe" ${|} StrCpy $0 "--update" ${|}
    DetailPrint "$(draggyWslInstalling)"
    ; The installer is 32-bit, and System32 would otherwise lead to SysWOW64, which has no wsl.exe.
    ${DisableX64FSRedirection}
    ExecShellWait "runas" "${SYSTEM_DIR}\wsl.exe" "$0"
    ${EnableX64FSRedirection}
    ${If} ${FileExists} "${WSL_DIR}\wslc.exe"
      ; The app's resume marker (vm::windows::Setup): after the restart it imports the image without asking again.
      CreateDirectory "${DATA_DIR}\sandbox\wsl"
      FileOpen $1 "${DATA_DIR}\sandbox\wsl\setup-requested" w
      FileClose $1
      ${IfThen} $0 != "--update" ${|} SetRebootFlag true ${|}
    ${Else}
      DetailPrint "$(draggyWslNotSetUp)"
      MessageBox MB_ICONINFORMATION|MB_OK "$(draggyWslNotSetUp)" /SD IDOK
    ${EndIf}
  ${EndIf}
!macroend

; English is the installer's only language; 1033 is its id, since LANG_ENGLISH is defined only further down.
LangString draggyWslInstalling 1033 "Setting up WSL for the command sandbox. Windows asks for administrator rights."
LangString draggyWslNotSetUp 1033 "The command sandbox was not set up, because WSL could not be installed or updated. Draggy still works and asks before each command it runs. To set up the sandbox later, run this installer again."

; Runs before Tauri copies files. Closes a running app and removes the Electron build, leaving %APPDATA%\Draggy alone.
; With _?= the Electron uninstaller leaves itself and its folder behind, and every later install would run it again.
!macro NSIS_HOOK_PREINSTALL
  nsExec::ExecToLog 'taskkill /F /IM Draggy.exe /T'
  ${If} ${FileExists} "$LOCALAPPDATA\Programs\Draggy\Uninstall Draggy.exe"
    ExecWait '"$LOCALAPPDATA\Programs\Draggy\Uninstall Draggy.exe" /S _?=$LOCALAPPDATA\Programs\Draggy'
    Delete "$LOCALAPPDATA\Programs\Draggy\Uninstall Draggy.exe"
    RMDir "$LOCALAPPDATA\Programs\Draggy"
  ${EndIf}
  ${If} ${FileExists} "$PROGRAMFILES64\Draggy\Uninstall Draggy.exe"
    ExecWait '"$PROGRAMFILES64\Draggy\Uninstall Draggy.exe" /S _?=$PROGRAMFILES64\Draggy'
    Delete "$PROGRAMFILES64\Draggy\Uninstall Draggy.exe"
    RMDir "$PROGRAMFILES64\Draggy"
  ${EndIf}
!macroend

; The command sandbox needs WSL, which only an administrator can install. A first install asks once; updates (/UPDATE),
; silent (/S) and passive (/P) installs never ask, so they stay silent. Without WSL the app offers this step on a button.
!macro NSIS_HOOK_POSTINSTALL
  !insertmacro DRAGGY_REMOVE_OLD_LAUNCHER
  ${If} $UpdateMode <> 1
  ${AndIf} $PassiveMode <> 1
  ${AndIfNot} ${Silent}
    !insertmacro DRAGGY_SETUP_WSL "$PROGRAMFILES64\WSL" "$WINDIR\System32" "$APPDATA\Draggy"
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro DRAGGY_REMOVE_OLD_LAUNCHER
!macroend

; Earlier builds installed the Windows sandbox launcher here; nothing runs it now and Tauri removes only its own files.
; RMDir without /r keeps the folder when anything else is in it.
!macro DRAGGY_REMOVE_OLD_LAUNCHER
  Delete "$INSTDIR\sandbox\draggy-sandbox.exe"
  RMDir "$INSTDIR\sandbox"
!macroend

; WSL 3 puts wslc.exe in WSL_DIR. That file decides, not wsl.exe's exit code: it exits 0 when it did nothing.
; Takes the folders as arguments so a test can stand in for WSL. Uses $0 and $1. The app's button runs the same step,
; and a test in core/crates/tools/src/vm/windows.rs checks these lines against it.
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
LangString draggyWslNotSetUp 1033 "The command sandbox was not set up, because WSL could not be installed or updated. Draggy still works and asks before each command it runs. To set up the sandbox later, press Set up WSL in Draggy or run this installer again."

; Double-clicking a newer installer installs over the old version: the welcome page's Next borrows passive mode, so
; Tauri's page offering to uninstall first and the folder page are skipped. Installing gives it back.
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE DraggyInstallOver
Var DraggyInstallOver

; Runs before Tauri copies files. Closes a running app and removes the Electron build, leaving %APPDATA%\Draggy alone.
; With _?= the Electron uninstaller leaves itself and its folder behind, and every later install would run it again.
!macro NSIS_HOOK_PREINSTALL
  ${IfThen} $DraggyInstallOver = 1 ${|} StrCpy $PassiveMode 0 ${|}
  nsExec::ExecToLog 'taskkill /F /IM Draggy.exe /T'
  !insertmacro DRAGGY_REMOVE_ELECTRON "$LOCALAPPDATA\Programs\Draggy"
  !insertmacro DRAGGY_REMOVE_ELECTRON "$PROGRAMFILES64\Draggy"
!macroend

; The Electron uninstaller deletes Draggy.lnk on the desktop and in the Start menu, and an update (/UPDATE) makes
; no shortcuts, so the ones there before it ran are made again. Uses $R0 and $R1; SetLnkAppUserModelId uses $0 to $5.
!macro DRAGGY_REMOVE_ELECTRON DIR
  ${If} ${FileExists} "${DIR}\Uninstall Draggy.exe"
    StrCpy $R0 0
    StrCpy $R1 0
    ${IfThen} ${FileExists} "$DESKTOP\Draggy.lnk" ${|} StrCpy $R0 1 ${|}
    ${IfThen} ${FileExists} "$SMPROGRAMS\Draggy.lnk" ${|} StrCpy $R1 1 ${|}
    ExecWait '"${DIR}\Uninstall Draggy.exe" /S _?=${DIR}'
    Delete "${DIR}\Uninstall Draggy.exe"
    RMDir "${DIR}"
    ${If} $R0 = 1
    ${AndIfNot} ${FileExists} "$DESKTOP\Draggy.lnk"
      CreateShortcut "$DESKTOP\Draggy.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
      !insertmacro SetLnkAppUserModelId "$DESKTOP\Draggy.lnk"
    ${EndIf}
    ${If} $R1 = 1
    ${AndIfNot} ${FileExists} "$SMPROGRAMS\Draggy.lnk"
      CreateShortcut "$SMPROGRAMS\Draggy.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
      !insertmacro SetLnkAppUserModelId "$SMPROGRAMS\Draggy.lnk"
    ${EndIf}
  ${EndIf}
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
  ${If} $UpdateMode <> 1
  ${AndIf} $PassiveMode <> 1
    !insertmacro DRAGGY_WHAT_STAYS "$APPDATA\Draggy" "$PROGRAMFILES64\WSL"
    ${IfThen} $0 != "" ${|} MessageBox MB_ICONINFORMATION|MB_OK "$(draggyStays)$0" /SD IDOK ${|}
  ${EndIf}
!macroend

; Sets $0 to the list of what an uninstall leaves behind, or to "" when nothing is left.
; Takes the folders as arguments so a test can stand in for them. Uses $1.
!macro DRAGGY_WHAT_STAYS DATA_DIR WSL_DIR
  StrCpy $0 ""
  ${IfThen} ${FileExists} "${DATA_DIR}\*.*" ${|} StrCpy $0 "$0$\r$\n- $(draggyStaysData)${DATA_DIR}" ${|}
  ${IfThen} ${FileExists} "${WSL_DIR}\wsl.exe" ${|} StrCpy $0 "$0$\r$\n- WSL" ${|}
  ${If} ${FileExists} "${WSL_DIR}\wslc.exe"
    ; Each user has their own image store, so only this user's list tells. findstr exits 0 when a line names it.
    nsExec::Exec /TIMEOUT=30000 '"$SYSDIR\cmd.exe" /c ""${WSL_DIR}\wslc.exe" image list | findstr /c:draggy-sandbox"'
    Pop $1
    ${IfThen} $1 == 0 ${|} StrCpy $0 "$0$\r$\n- $(draggyStaysImage)" ${|}
  ${EndIf}
!macroend

; The command sandbox needs WSL, which only an administrator can install. A first install asks once; updates (/UPDATE),
; silent (/S) and passive (/P) installs never ask, so they stay silent. Without WSL the app offers this step on a button.
!macro NSIS_HOOK_POSTINSTALL
  ; The uninstaller asks for a language unless the installer saved one where MUI_UNGETLANGUAGE reads it.
  WriteRegStr "${MUI_LANGDLL_REGISTRY_ROOT}" "${MUI_LANGDLL_REGISTRY_KEY}" "${MUI_LANGDLL_REGISTRY_VALUENAME}" $LANGUAGE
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

; The installer speaks the app's four languages. Hooks are read before the LANG_ defines, so the ids are numbers:
; 1033 English, 1036 French, 1034 Spanish, 1049 Russian.
LangString draggyWslInstalling 1033 "Setting up WSL for the command sandbox. Windows asks for administrator rights."
LangString draggyWslInstalling 1036 "Installation de WSL pour le bac à sable des commandes. Windows demande les droits administrateur."
LangString draggyWslInstalling 1034 "Preparando WSL para el entorno aislado de comandos. Windows te pedirá permisos de administrador."
LangString draggyWslInstalling 1049 "Настройка WSL для изолированной среды команд. Windows запросит права администратора."
LangString draggyWslNotSetUp 1033 "The command sandbox was not set up, because WSL could not be installed or updated. Draggy still works and asks before each command it runs. To set up the sandbox later, press Set up WSL in Draggy or run this installer again."
LangString draggyWslNotSetUp 1036 "Le bac à sable des commandes n'a pas été installé, car WSL n'a pas pu être installé ou mis à jour. Draggy fonctionne quand même et demande avant chaque commande qu'il exécute. Pour installer le bac à sable plus tard, appuyez sur Configurer WSL dans Draggy ou relancez cet installateur."
LangString draggyWslNotSetUp 1034 "El entorno aislado de comandos no se preparó porque WSL no se pudo instalar ni actualizar. Draggy sigue funcionando y pregunta antes de cada comando que ejecuta. Para prepararlo más tarde, pulsa Preparar WSL en Draggy o vuelve a ejecutar este instalador."
LangString draggyWslNotSetUp 1049 "Изолированная среда для команд не настроена: WSL не удалось установить или обновить. Draggy работает и спрашивает перед каждой командой, которую выполняет. Чтобы настроить её позже, нажмите «Настроить WSL» в Draggy или запустите этот установщик ещё раз."
LangString draggyStays 1033 "Draggy is uninstalled. These stay on this computer:"
LangString draggyStays 1036 "Draggy est désinstallé. Ces éléments restent sur cet ordinateur :"
LangString draggyStays 1034 "Draggy se ha desinstalado. Esto sigue en tu equipo:"
LangString draggyStays 1049 "Draggy удалён. На компьютере остаются:"
LangString draggyStaysData 1033 "Your data folder: "
LangString draggyStaysData 1036 "Votre dossier de données : "
LangString draggyStaysData 1034 "Tu carpeta de datos: "
LangString draggyStaysData 1049 "Ваша папка с данными: "
LangString draggyStaysImage 1033 "The command sandbox image in WSL"
LangString draggyStaysImage 1036 "L'image du bac à sable des commandes dans WSL"
LangString draggyStaysImage 1034 "La imagen del entorno aislado de comandos en WSL"
LangString draggyStaysImage 1049 "Образ изолированной среды для команд в WSL"

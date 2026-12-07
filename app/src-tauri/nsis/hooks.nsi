; Double-clicking a newer installer installs over the old version: the welcome page's Next borrows passive mode, so
; Tauri's page offering to uninstall first and the folder page are skipped. Installing gives it back.
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE DraggyInstallOver
Var DraggyInstallOver
; The welcome page also asks whether to install the draggy command, so a double-click update shows the choice too.
!define MUI_PAGE_CUSTOMFUNCTION_SHOW DraggyCliShow
!define MUI_CUSTOMFUNCTION_GUIINIT DraggyCliGuiInit
Var DraggyCli
Var DraggyDesktopLink
Var DraggyStartLink

; Runs before Tauri copies files. Closes a running app and removes the Electron build, leaving %APPDATA%\Draggy alone.
; With _?= the Electron uninstaller leaves itself and its folder behind, and every later install would run it again.
!macro NSIS_HOOK_PREINSTALL
  ${IfThen} $DraggyInstallOver = 1 ${|} StrCpy $PassiveMode 0 ${|}
  ; /IM ignores case, so this also stops a running draggy command, which would keep bin\draggy.exe locked.
  nsExec::ExecToLog 'taskkill /F /IM Draggy.exe /T'
  !insertmacro DRAGGY_CLI_CHOICE
  ; The Electron uninstaller deletes Draggy.lnk on the desktop and in the Start menu, and an update (/UPDATE) makes
  ; no shortcuts. POSTINSTALL makes the ones noted here again, once the new exe and its icon are in place.
  ${IfThen} ${FileExists} "$DESKTOP\Draggy.lnk" ${|} StrCpy $DraggyDesktopLink 1 ${|}
  ${IfThen} ${FileExists} "$SMPROGRAMS\Draggy.lnk" ${|} StrCpy $DraggyStartLink 1 ${|}
  !insertmacro DRAGGY_REMOVE_ELECTRON "$LOCALAPPDATA\Programs\Draggy"
  !insertmacro DRAGGY_REMOVE_ELECTRON "$PROGRAMFILES64\Draggy"
!macroend

!macro DRAGGY_REMOVE_ELECTRON DIR
  ${If} ${FileExists} "${DIR}\Uninstall Draggy.exe"
    ExecWait '"${DIR}\Uninstall Draggy.exe" /S _?=${DIR}'
    Delete "${DIR}\Uninstall Draggy.exe"
    RMDir "${DIR}"
  ${EndIf}
!macroend

!macro DRAGGY_RESTORE_LINK LINK NOTED
  ${If} ${NOTED} = 1
  ${AndIfNot} ${FileExists} "${LINK}"
    CreateShortcut "${LINK}" "$INSTDIR\${MAINBINARYNAME}.exe"
    !insertmacro SetLnkAppUserModelId "${LINK}"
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

  ; Before any page, so Tauri's reinstall page, which can uninstall first, cannot reset the choice.
  Function DraggyCliGuiInit
    !insertmacro DRAGGY_CLI_CHOICE
  FunctionEnd

  ; The welcome text ends at 175u, and the page at 193u.
  Function DraggyCliShow
    ${NSD_CreateCheckbox} 120u 177u 195u 10u "$(draggyCli)"
    Pop $0
    SetCtlColors $0 "" "${MUI_BGCOLOR}"
    ${IfThen} $DraggyCli = 1 ${|} ${NSD_Check} $0 ${|}
    ${NSD_OnClick} $0 DraggyCliClick
  FunctionEnd

  Function DraggyCliClick
    Pop $0
    ${NSD_GetState} $0 $DraggyCli
  FunctionEnd
!macroend

; Sets $DraggyCli once: 0 with /NOCLI, else the choice the last install saved, else 1. Uses $0.
!macro DRAGGY_CLI_CHOICE
  ${If} $DraggyCli == ""
    StrCpy $DraggyCli 1
    ReadRegDWORD $0 HKCU "${MANUPRODUCTKEY}" "InstallCli"
    ${IfThen} $0 == "0" ${|} StrCpy $DraggyCli 0 ${|}
    ClearErrors
    ${GetOptions} $CMDLINE "/NOCLI" $0
    ${IfNotThen} ${Errors} ${|} StrCpy $DraggyCli 0 ${|}
  ${EndIf}
!macroend

; Chosen: bin\draggy.exe stays and its folder goes at the end of the user's Path, so an earlier draggy still wins.
; Not chosen: both go. draggy-win edits the Path, since NSIS strings stop at 1024 characters. Uses $0.
!macro DRAGGY_CLI_APPLY
  ${If} $DraggyCli = 1
    nsExec::Exec '"$INSTDIR\${MAINBINARYNAME}.exe" --cli-path add "$INSTDIR\bin"'
  ${Else}
    Delete "$INSTDIR\bin\draggy.exe"
    RMDir "$INSTDIR\bin"
    nsExec::Exec '"$INSTDIR\${MAINBINARYNAME}.exe" --cli-path remove "$INSTDIR\bin"'
  ${EndIf}
  Pop $0
  ${IfThen} $0 != 0 ${|} DetailPrint "$(draggyCliPathFailed)$0" ${|}
  WriteRegDWORD HKCU "${MANUPRODUCTKEY}" "InstallCli" $DraggyCli
!macroend

; Tauri's "Delete the application data" box removes folders named after the bundle id, which Draggy never uses.
; Everything Draggy writes, the WebView2 profile included, is in %APPDATA%\Draggy. Updates (/UPDATE) keep it.
; rd removes a junction or directory link without entering it; NSIS's RMDir /r would empty the folder it points to.
; The list of what stays is left out when Tauri's reinstall page runs this uninstaller in place, mid-install.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    nsExec::Exec '"$SYSDIR\cmd.exe" /c rd /s /q "$APPDATA\Draggy"'
    Pop $0
  ${EndIf}
  ${If} $UpdateMode <> 1
  ${AndIf} $PassiveMode <> 1
  ${AndIfNot} ${Silent}
  ${AndIf} $EXEDIR != $INSTDIR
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
    DetailPrint "$(draggyStaysChecking)"
    nsExec::Exec /TIMEOUT=30000 '"$SYSDIR\cmd.exe" /c ""${WSL_DIR}\wslc.exe" image list | findstr /c:draggy-sandbox"'
    Pop $1
    ${IfThen} $1 == 0 ${|} StrCpy $0 "$0$\r$\n- $(draggyStaysImage)" ${|}
  ${EndIf}
!macroend

; The command sandbox needs WSL, which only an administrator can install. An install someone runs by hand, over an older
; version too, asks once; updates (/UPDATE), silent and passive installs never ask. The app offers this step on a button.
; Every install, those included, leaves the resume marker once WSL can run the sandbox, so the app imports the image on its
; next start without asking.
!macro NSIS_HOOK_POSTINSTALL
  ; The uninstaller asks for a language unless the installer saved one where MUI_UNGETLANGUAGE reads it.
  WriteRegStr "${MUI_LANGDLL_REGISTRY_ROOT}" "${MUI_LANGDLL_REGISTRY_KEY}" "${MUI_LANGDLL_REGISTRY_VALUENAME}" $LANGUAGE
  !insertmacro DRAGGY_REMOVE_OLD_LAUNCHER
  !insertmacro DRAGGY_RESTORE_LINK "$DESKTOP\Draggy.lnk" $DraggyDesktopLink
  !insertmacro DRAGGY_RESTORE_LINK "$SMPROGRAMS\Draggy.lnk" $DraggyStartLink
  !insertmacro DRAGGY_CLI_APPLY
  ${If} $UpdateMode <> 1
  ${AndIf} $PassiveMode <> 1
  ${AndIfNot} ${Silent}
    !insertmacro DRAGGY_SETUP_WSL "$PROGRAMFILES64\WSL" "$WINDIR\System32" "$APPDATA\Draggy"
  ${EndIf}
  !insertmacro DRAGGY_RESUME_SANDBOX "$PROGRAMFILES64\WSL" "$APPDATA\Draggy"
!macroend

; The app reads the marker only while the image is missing, and removes it once the import is done.
!macro DRAGGY_RESUME_SANDBOX WSL_DIR DATA_DIR
  ${If} ${FileExists} "${WSL_DIR}\wslc.exe"
    CreateDirectory "${DATA_DIR}\sandbox\wsl"
    FileOpen $1 "${DATA_DIR}\sandbox\wsl\setup-requested" w
    FileClose $1
  ${EndIf}
!macroend

; A running draggy command keeps bin\draggy.exe locked. An update keeps the Path entry and the saved choice.
!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro DRAGGY_REMOVE_OLD_LAUNCHER
  nsExec::Exec 'taskkill /F /IM draggy.exe /T'
  Pop $0
  ${If} $UpdateMode <> 1
    nsExec::Exec '"$INSTDIR\${MAINBINARYNAME}.exe" --cli-path remove "$INSTDIR\bin"'
    Pop $0
    DeleteRegValue HKCU "${MANUPRODUCTKEY}" "InstallCli"
  ${EndIf}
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
LangString draggyWslInstalling 1036 "Configuration de WSL pour le bac à sable. Windows vous demande les droits d'administrateur."
LangString draggyWslInstalling 1034 "Preparando WSL para el entorno aislado. Windows te pide permisos de administrador."
LangString draggyWslInstalling 1049 "Настройка WSL для песочницы. Windows запросит у вас права администратора."
LangString draggyWslNotSetUp 1033 "The command sandbox was not set up, because WSL could not be installed or updated. Draggy still works and asks before each command it runs. To set up the sandbox later, press Set up WSL in Draggy or run this installer again."
LangString draggyWslNotSetUp 1036 "Le bac à sable n'a pas été installé, car WSL n'a pas pu être installé ou mis à jour. Draggy fonctionne quand même et demande avant chaque commande qu'il exécute. Pour installer le bac à sable plus tard, cliquez sur Configurer WSL dans Draggy ou relancez ce programme d'installation."
LangString draggyWslNotSetUp 1034 "El entorno aislado no se preparó porque WSL no se pudo instalar ni actualizar. Draggy sigue funcionando y pregunta antes de cada comando que ejecuta. Para prepararlo más tarde, pulsa Preparar WSL en Draggy o vuelve a ejecutar este instalador."
LangString draggyWslNotSetUp 1049 "Песочница не настроена: WSL не удалось установить или обновить. Draggy работает и спрашивает перед каждой командой, которую выполняет. Чтобы настроить песочницу позже, нажмите «Настроить WSL» в Draggy или запустите этот установщик ещё раз."
LangString draggyStays 1033 "Draggy is uninstalled. These stay on this computer:"
LangString draggyStays 1036 "Draggy est désinstallé. Ces éléments restent sur cet ordinateur :"
LangString draggyStays 1034 "Draggy se ha desinstalado. Esto sigue en tu equipo:"
LangString draggyStays 1049 "Draggy удалён. На компьютере остаются:"
LangString draggyStaysData 1033 "Your data folder: "
LangString draggyStaysData 1036 "Votre dossier de données : "
LangString draggyStaysData 1034 "Tu carpeta de datos: "
LangString draggyStaysData 1049 "Ваша папка с данными: "
LangString draggyStaysImage 1033 "The command sandbox image in WSL"
LangString draggyStaysImage 1036 "L'image du bac à sable dans WSL"
LangString draggyStaysImage 1034 "La imagen del entorno aislado en WSL"
LangString draggyStaysImage 1049 "Образ песочницы в WSL"
LangString draggyStaysChecking 1033 "Looking for the command sandbox image in WSL"
LangString draggyStaysChecking 1036 "Recherche de l'image du bac à sable dans WSL"
LangString draggyStaysChecking 1034 "Buscando la imagen del entorno aislado en WSL"
LangString draggyStaysChecking 1049 "Поиск образа песочницы в WSL"
LangString draggyCli 1033 "Install the draggy command line tool"
LangString draggyCli 1036 "Installer l'outil en ligne de commande draggy"
LangString draggyCli 1034 "Instalar la herramienta de línea de comandos draggy"
LangString draggyCli 1049 "Установить инструмент командной строки draggy"
LangString draggyCliPathFailed 1033 "Could not change the Path for the draggy command. Exit code: "
LangString draggyCliPathFailed 1036 "Impossible de modifier le Path pour la commande draggy. Code de sortie : "
LangString draggyCliPathFailed 1034 "No se pudo cambiar el Path para el comando draggy. Código de salida: "
LangString draggyCliPathFailed 1049 "Не удалось изменить Path для команды draggy. Код выхода: "

import { translations } from "../translations";

export type RemoteLanguage = "en" | "fr" | "es" | "ru";

const sharedKeys: Record<RemoteLanguage, Record<string, string>> = {
  en: {
    chat: "chatMode", code: "codeMode", projects: "projects", models: "models", extensions: "extensions", terminal: "terminal", git: "git",
    connected: "remoteConnected", connecting: "remoteConnecting", working: "working", newChat: "newDiscussion", stop: "stopGenerating", send: "send",
    loading: "loading", refresh: "refresh", noProjects: "noProjectsYet", selectProject: "remoteProject", projectFiles: "projectFiles",
    noFiles: "noFilesYet", file: "modelFile", folder: "projectFolder", back: "browserBack", save: "save", delete: "delete", close: "closeDialog", cancel: "cancel",
    binary: "previewUnavailable", workspace: "remoteProject", gitStatus: "gitCheckedStatus", diff: "gitShowDiff", log: "researchRunNotes", branches: "gitNoBranches",
    stage: "gitKind_added", unstage: "gitKind_deleted", commit: "gitSwitchBranch", checkout: "gitSwitchBranch", commitMessage: "messageModel",
    noChanges: "gitClean", noGit: "gitNoCommits", branch: "gitSwitchBranch", engine: "engineAbout", running: "stateRunning", stopped: "stateNotRunning",
    start: "remotePair", deleteModel: "removeModelTitle", installedModels: "engineModelsTitle", noModels: "noModelsFound", searchModels: "searchModelsPlaceholder",
    downloadModel: "downloadModel", url: "providerAddress", filename: "modelFile", extensionServers: "extensionServers", skills: "skillSuggestionsTitle",
    noExtensions: "noRemoteServers", noSkills: "noSkillsYet", startServer: "start", stopServer: "stop", tools: "tools", readSkill: "skillInstructions",
    enabled: "mcpEnabled", disabled: "mcpDisabled", newTerminal: "terminalNew", shell: "shellTab", terminalInput: "ruleCommandPlaceholder",
    terminalEnded: "terminalExited", terminalClosed: "terminalExited", noTerminal: "terminalUnavailable", noWorkspace: "noProjectsYet",
    desktopApproval: "approvalNeeded", approval: "approvalNeeded", allow: "allowOnce", deny: "approvalNo", allowed: "approvalAllowed", denied: "approvalDeclined",
    requestFailed: "errorFallback", notConnected: "remoteIdle", badHandshake: "errorFallback", paired: "remotePaired", couldNotReadResponse: "errorFallback",
  },
  fr: {
    chat: "chatMode", code: "codeMode", projects: "projects", models: "models", extensions: "extensions", terminal: "terminal", git: "git",
    connected: "remoteConnected", connecting: "remoteConnecting", working: "working", newChat: "newDiscussion", stop: "stopGenerating", send: "send",
    loading: "loading", refresh: "refresh", noProjects: "noProjectsYet", selectProject: "remoteProject", projectFiles: "projectFiles",
    noFiles: "noFilesYet", file: "modelFile", folder: "projectFolder", back: "browserBack", save: "save", delete: "delete", close: "closeDialog", cancel: "cancel",
    binary: "previewUnavailable", workspace: "remoteProject", gitStatus: "gitCheckedStatus", diff: "gitShowDiff", log: "researchRunNotes", branches: "gitNoBranches",
    stage: "gitKind_added", unstage: "gitKind_deleted", commit: "gitSwitchBranch", checkout: "gitSwitchBranch", commitMessage: "messageModel",
    noChanges: "gitClean", noGit: "gitNoCommits", branch: "gitSwitchBranch", engine: "engineAbout", running: "stateRunning", stopped: "stateNotRunning",
    start: "remotePair", deleteModel: "removeModelTitle", installedModels: "engineModelsTitle", noModels: "noModelsFound", searchModels: "searchModelsPlaceholder",
    downloadModel: "downloadModel", url: "providerAddress", filename: "modelFile", extensionServers: "extensionServers", skills: "skillSuggestionsTitle",
    noExtensions: "noRemoteServers", noSkills: "noSkillsYet", startServer: "start", stopServer: "stop", tools: "tools", readSkill: "skillInstructions",
    enabled: "mcpEnabled", disabled: "mcpDisabled", newTerminal: "terminalNew", shell: "shellTab", terminalInput: "ruleCommandPlaceholder",
    terminalEnded: "terminalExited", terminalClosed: "terminalExited", noTerminal: "terminalUnavailable", noWorkspace: "noProjectsYet",
    desktopApproval: "approvalNeeded", approval: "approvalNeeded", allow: "allowOnce", deny: "approvalNo", allowed: "approvalAllowed", denied: "approvalDeclined",
    requestFailed: "errorFallback", notConnected: "remoteIdle", badHandshake: "errorFallback", paired: "remotePaired", couldNotReadResponse: "errorFallback",
  },
  es: {
    chat: "chatMode", code: "codeMode", projects: "projects", models: "models", extensions: "extensions", terminal: "terminal", git: "git",
    connected: "remoteConnected", connecting: "remoteConnecting", working: "working", newChat: "newDiscussion", stop: "stopGenerating", send: "send",
    loading: "loading", refresh: "refresh", noProjects: "noProjectsYet", selectProject: "remoteProject", projectFiles: "projectFiles",
    noFiles: "noFilesYet", file: "modelFile", folder: "projectFolder", back: "browserBack", save: "save", delete: "delete", close: "closeDialog", cancel: "cancel",
    binary: "previewUnavailable", workspace: "remoteProject", gitStatus: "gitCheckedStatus", diff: "gitShowDiff", log: "researchRunNotes", branches: "gitNoBranches",
    stage: "gitKind_added", unstage: "gitKind_deleted", commit: "gitSwitchBranch", checkout: "gitSwitchBranch", commitMessage: "messageModel",
    noChanges: "gitClean", noGit: "gitNoCommits", branch: "gitSwitchBranch", engine: "engineAbout", running: "stateRunning", stopped: "stateNotRunning",
    start: "remotePair", deleteModel: "removeModelTitle", installedModels: "engineModelsTitle", noModels: "noModelsFound", searchModels: "searchModelsPlaceholder",
    downloadModel: "downloadModel", url: "providerAddress", filename: "modelFile", extensionServers: "extensionServers", skills: "skillSuggestionsTitle",
    noExtensions: "noRemoteServers", noSkills: "noSkillsYet", startServer: "start", stopServer: "stop", tools: "tools", readSkill: "skillInstructions",
    enabled: "mcpEnabled", disabled: "mcpDisabled", newTerminal: "terminalNew", shell: "shellTab", terminalInput: "ruleCommandPlaceholder",
    terminalEnded: "terminalExited", terminalClosed: "terminalExited", noTerminal: "terminalUnavailable", noWorkspace: "noProjectsYet",
    desktopApproval: "approvalNeeded", approval: "approvalNeeded", allow: "allowOnce", deny: "approvalNo", allowed: "approvalAllowed", denied: "approvalDeclined",
    requestFailed: "errorFallback", notConnected: "remoteIdle", badHandshake: "errorFallback", paired: "remotePaired", couldNotReadResponse: "errorFallback",
  },
  ru: {
    chat: "chatMode", code: "codeMode", projects: "projects", models: "models", extensions: "extensions", terminal: "terminal", git: "git",
    connected: "remoteConnected", connecting: "remoteConnecting", working: "working", newChat: "newDiscussion", stop: "stopGenerating", send: "send",
    loading: "loading", refresh: "refresh", noProjects: "noProjectsYet", selectProject: "remoteProject", projectFiles: "projectFiles",
    noFiles: "noFilesYet", file: "modelFile", folder: "projectFolder", back: "browserBack", save: "save", delete: "delete", close: "closeDialog", cancel: "cancel",
    binary: "previewUnavailable", workspace: "remoteProject", gitStatus: "gitCheckedStatus", diff: "gitShowDiff", log: "researchRunNotes", branches: "gitNoBranches",
    stage: "gitKind_added", unstage: "gitKind_deleted", commit: "gitSwitchBranch", checkout: "gitSwitchBranch", commitMessage: "messageModel",
    noChanges: "gitClean", noGit: "gitNoCommits", branch: "gitSwitchBranch", engine: "engineAbout", running: "stateRunning", stopped: "stateNotRunning",
    start: "remotePair", deleteModel: "removeModelTitle", installedModels: "engineModelsTitle", noModels: "noModelsFound", searchModels: "searchModelsPlaceholder",
    downloadModel: "downloadModel", url: "providerAddress", filename: "modelFile", extensionServers: "extensionServers", skills: "skillSuggestionsTitle",
    noExtensions: "noRemoteServers", noSkills: "noSkillsYet", startServer: "start", stopServer: "stop", tools: "tools", readSkill: "skillInstructions",
    enabled: "mcpEnabled", disabled: "mcpDisabled", newTerminal: "terminalNew", shell: "shellTab", terminalInput: "ruleCommandPlaceholder",
    terminalEnded: "terminalExited", terminalClosed: "terminalExited", noTerminal: "terminalUnavailable", noWorkspace: "noProjectsYet",
    desktopApproval: "approvalNeeded", approval: "approvalNeeded", allow: "allowOnce", deny: "approvalNo", allowed: "approvalAllowed", denied: "approvalDeclined",
    requestFailed: "errorFallback", notConnected: "remoteIdle", badHandshake: "errorFallback", paired: "remotePaired", couldNotReadResponse: "errorFallback",
  },
};

const extras: Record<RemoteLanguage, Record<string, string>> = {
  en: { disconnected: "Disconnected. Reconnecting…", offline: "Draggy is not running. Reconnecting…", pairing: "Pairing…", scan: "Scan the QR code in Draggy under Settings → Remote access.", pairingFailed: "Pairing failed. Open a new code and scan it again.", connectionError: "Could not connect.", forgot: "Forget", ask: "Ask Draggy", request: "Request", saved: "Saved on the desktop.", noFiles: "This folder is empty.", noGit: "This folder is not a git repository.", noChanges: "No changes.", noModels: "No local models found.", noExtensions: "No extension servers are running.", noSkills: "No skills found.", terminalInput: "Type a command", noTerminal: "Open a terminal first.", noWorkspace: "Choose a project first.", desktopApproval: "The desktop will ask before this change.", rpcTimeout: "The desktop did not answer in time."
 },
  fr: { disconnected: "Déconnecté. Nouvelle connexion…", offline: "Draggy ne fonctionne pas. Nouvelle connexion…", pairing: "Association…", scan: "Scannez le QR code dans Draggy, Paramètres → Accès à distance.", pairingFailed: "Association impossible. Ouvrez un nouveau code et scannez-le.", connectionError: "Connexion impossible.", forgot: "Oublier", ask: "Demandez à Draggy", request: "Demande", saved: "Enregistré sur le bureau.", noFiles: "Ce dossier est vide.", noGit: "Ce dossier n’est pas un dépôt git.", noChanges: "Aucune modification.", noModels: "Aucun modèle local trouvé.", noExtensions: "Aucun serveur d’extension ne fonctionne.", noSkills: "Aucune compétence trouvée.", terminalInput: "Tapez une commande", noTerminal: "Ouvrez d’abord un terminal.", noWorkspace: "Choisissez d’abord un projet.", desktopApproval: "Le bureau demandera une confirmation avant ce changement.", rpcTimeout: "Le bureau n’a pas répondu à temps."
 },
  es: { disconnected: "Desconectado. Reconectando…", offline: "Draggy no está ejecutándose. Reconectando…", pairing: "Vinculando…", scan: "Escanea el código QR en Draggy, Ajustes → Acceso remoto.", pairingFailed: "No se pudo vincular. Abre un nuevo código y escanéalo.", connectionError: "No se pudo conectar.", forgot: "Olvidar", ask: "Pregunta a Draggy", request: "Solicitud", saved: "Guardado en el escritorio.", noFiles: "Esta carpeta está vacía.", noGit: "Esta carpeta no es un repositorio git.", noChanges: "Sin cambios.", noModels: "No se encontraron modelos locales.", noExtensions: "No hay servidores de extensiones en ejecución.", noSkills: "No se encontraron habilidades.", terminalInput: "Escribe un comando", noTerminal: "Abre un terminal primero.", noWorkspace: "Elige un proyecto primero.", desktopApproval: "El escritorio pedirá confirmación antes de este cambio.", rpcTimeout: "El escritorio no respondió a tiempo."
 },
  ru: { disconnected: "Отключён. Переподключение…", offline: "Draggy не работает. Переподключение…", pairing: "Привязка…", scan: "Отсканируйте QR-код в Draggy: Настройки → Удалённый доступ.", pairingFailed: "Не удалось привязать. Откройте новый код и отсканируйте его.", connectionError: "Не удалось подключиться.", forgot: "Забыть", ask: "Спросите Draggy", request: "Запрос", saved: "Сохранено на компьютере.", noFiles: "Эта папка пуста.", noGit: "Эта папка не является git-репозиторием.", noChanges: "Нет изменений.", noModels: "Локальные модели не найдены.", noExtensions: "Серверы расширений не запущены.", noSkills: "Навыки не найдены.", terminalInput: "Введите команду", noTerminal: "Сначала откройте терминал.", noWorkspace: "Сначала выберите проект.", desktopApproval: "Компьютер запросит подтверждение перед этим изменением.", rpcTimeout: "Компьютер не ответил вовремя."
 },
};

export const remoteMessages = Object.fromEntries(
  (["en", "fr", "es", "ru"] as RemoteLanguage[]).map((language) => [language, {
    ...Object.fromEntries(Object.entries(sharedKeys[language]).map(([key, shared]) => [key, translations[language][shared] ?? translations.en[shared] ?? key])),
    ...extras[language],
  }]),
) as Record<RemoteLanguage, Record<string, string>>;

export function remoteText(language: RemoteLanguage, key: string): string {
  return remoteMessages[language]?.[key] ?? remoteMessages.en[key] ?? key;
}

import { setPendingPersona, takePendingPersona } from "../chat/personas";
import { chatsDeleted } from "../routines/history";
import { useShellTabs } from "../terminal/useShellTabs";
import { latestForeground, watchTasks } from "../tasks/taskStore";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { Toast } from "../ui/Toast";
import type { PaletteItem } from "../ui/CommandPalette";
import { recallResults, useChatRecall } from "./useChatRecall";
import { sortSessions } from "./sessionView";
import { SearchDialog } from "./SearchDialog";
import { ShortcutsSheet } from "../ui/ShortcutsSheet";
import { useApiBridge } from "../api/useApiBridge";
import { useGitStatus } from "../project/useGitStatus";
import SettingsPage from "../settings/SettingsPage";
import { registerOverlay, topModal, wholeWindow } from "../ui/overlays";
import type { SettingsRequest } from "../settings/SettingsPage";
import { providePlace, returningTo } from "../reload/place";
import { askToReload } from "../reload/reload";
import { useUnfinished, whileUnfinished } from "../reload/unfinished";
import { SETTINGS_GROUPS, type OpenSettings, type SettingsTab } from "../settings/pages";
import { OLD_PLACES, wordsFor } from "../settings/searchWords";
import { ConfirmDialog } from "../settings/Controls";
import { planProgress, type PlanItem } from "../plan/plan";
import { initProjectMemory, type InitializedMemory } from "../project/scan";
import { setUiLanguage, useTranslator } from "../i18n";
import { ProjectRulesContext } from "../chat/projectRulesContext";
import { AnswerQuestionContext } from "../chat/questionContext";
import { OpenOutsideContext, fileLinkProblem, openFileProblem } from "../chat/openFileContext";
import { MediaProvider } from "../media/MediaProvider";
import type { ComposerQueue } from "../chat/composerQueue";
import { draftKeyFor, forgetDraft, returnToDraft, updateDraft } from "../chat/composerDrafts";
import { forgetOpenEdits } from "../chat/openEdits";
import { focusChatBox } from "../chat/typeAnywhere";
import { useUnsentVideos } from "../chat/unsentVideos";
import { logBreadcrumb, logSwallow, swallowed } from "../logger";
import { recipeFromChat } from "../routines/recipes";
import { markChangedRoutines } from "../routines/store";
import { transcriptFilename, transcriptText } from "../chat/transcriptExport";
import { forkAt } from "../chat/fork";
import { RewindDialog, type RewindRequest } from "../chat/RewindDialog";
import { canSwitchVersions } from "../agent/turnHistory";
import { copyPendingText, copyText, generateId, titleFromContent } from "../utils";
import type { Utterance } from "../voice/conversation";
import { listInstalledModels, modelLabel } from "../llama";
import { isRemote, levelPicked } from "../ai/providers";
import { CompareView } from "../compare/CompareView";
import { startCompare } from "../compare/startCompare";
import { newTemporaryChat } from "../chat/temporaryChat";
import type { CompareEntry } from "../compare/startCompare";
import { allToolNames, unregisterGroup } from "../tools/registry";
import type { ToolEnvironment } from "../tools/registry";
import { syncMcpTools } from "../tools/mcp";
import type { McpServerState } from "../tools/mcp";
import { storageProblemText, useSessions } from "./useSessions";
import { useShownChats } from "./chatLoading";
import { useChatNames } from "./useChatNames";
import { useAgentRuns } from "./useAgentRuns";
import { createAnswerNotices, useAnswerNotices } from "./answerNotices";
import { useBackgroundChats } from "./useBackgroundChats";
import { useKeepAwake } from "./useKeepAwake";
import { useRemoteHost } from "../remote/useRemoteHost";
import { rulesFor } from "../agent/permissionRules";
import { trustForTask } from "../agent/projectHooks";
import { useRecheckOnline } from "./useRecheckOnline";
import { ACTIVE_WORKSPACE_KEY, projectsProblemText, useWorkspaces } from "./useWorkspaces";
import { useRoleResolver } from "./modelRoles";
import { useSettingsFocus } from "./useSettingsFocus";
import { useSiteQuestions } from "./useSiteQuestions";
import { useSmartMove } from "./smartMove";
import { useShellLayout } from "./useShellLayout";
import { forgetFileTabs, useFileTabs, withFileTabs } from "./useFileTabs";
import { ProjectNameDialog } from "./ChatProjects";
import { Sidebar } from "./Sidebar";
import { TitleBar } from "./TitleBar";
import { useUpdateOffer } from "../updates/offer";
import { MainColumn } from "./MainColumn";
import { Dock } from "./Dock";
import {
  closePane,
  createDefaultDockLayout,
  filePane,
  filePathOf,
  isDockOpen,
  isPaneMaximized,
  migrateFilePane,
  openFilePane,
  openPane,
  type DockLayout,
  type PaneId,
} from "./dockLayout";
import { closedPanes, keepWithChat, rememberPane, viewPaneOf, withRememberedPanes, type ViewPane } from "./rememberedPanes";
import type { FirstDownload } from "../onboarding/useFirstDownload";
import {
  LAST_PROJECT_KEY,
  MODE_KEY,
  initialMode,
  chatProjectsOf,
  isChatProject,
  isProject,
  modeOf,
  patchForMode,
  projectsOf,
  runningInMode,
  settingsForMode,
  workspaceForMode,
  workspaceOfChat,
} from "./modes";
import type { AppMode } from "./modes";
import {
  DEFAULT_WORKSPACE_ID,
  fallbackWorkspace,
  isDefault,
  permissionModeOf,
  resolveSettings,
  sessionsIn,
  workspaceIdOf,
  workspaceLabel,
} from "../workspaces";
import { writeLocalStorage } from "../utils";
import { provideFileLinkOpener } from "../platform/stayInApp";
import { refreshModels } from "../providers/useProviders";
import type { FollowUp } from "../research/libraryView";
import type { RunSummary } from "../research/library";
import { useResumableResearch } from "../research/useResumable";
import { ChatUnreadBanner } from "../chat/ChatUnreadBanner";
import { ResearchResumeBanner } from "../chat/ResearchResumeBanner";
import BrowserConsentCards from "../chat/BrowserConsentCard";
import type { AppSettings, Attachment, ChatSession, InstalledSkill, Message, SessionImportRefusal, Workspace, QueuedMessage } from "../types";
import { nextView, TRANSCRIPT_VIEW_LABEL, TranscriptViewRevisionContext, type TranscriptView, viewOf } from "../chat/transcriptView";
import { skillsFor } from "../skills/skills";
import { clearCustomCommands, getCustomCommands, loadCustomCommands } from "../chat/customCommandStore";
import { startAgentSend, type AgentTurn } from "../chat/agentPolicy";
import { keptEffort, pickedEffort, sameGeneration, useChatGeneration, type Generation } from "./useChatGeneration";
import { takePendingNoLimits } from "../noLimits/chatFlag";
import { presetIdOf, setPendingPreset, takePendingPreset, usePendingPreset } from "../ai/sampling";
import { useNoLimits } from "../noLimits/useNoLimits";
import { useImageEngine } from "../images/useImageEngine";
import { fillComposer } from "../chat/mentions";
import { CrashNotice } from "../CrashNotice";
import { KeyringNotice } from "../settings/Keyring";
import { commandSandbox, refreshSandbox, sandboxTools, useSandbox, useVmBoot } from "./sandbox";
import { runsDrawingScripts } from "../chat/drawing/scripts";
import { browserAbsence, browserDriverReady, refreshBrowserDriver, useBrowserDriver } from "./browserDriver";
import { isTab, keyLabel, letterKey, modHeld, pressedKey } from "../ui/shortcuts";
import { settleSession } from "../storage";
import { backendError } from "../backendErrors";
import { ErrorBoundary } from "../ErrorBoundary";

/** What the person reads for each reason an archive was refused. */
const IMPORT_REFUSAL: Record<SessionImportRefusal, string> = {
  newer: "importSessionNewer",
  "too-large": "importSessionTooLarge",
  invalid: "importSessionInvalid",
};

export type ViewMode = "chat" | "files" | "talk" | "settings";

interface AppShellProps {
  model: string;
  settings: AppSettings;
  onUpdateSettings: React.Dispatch<React.SetStateAction<AppSettings>>;
  /** Why the settings could not be saved. */
  settingsProblem?: string | null;
  /** The app is open on the defaults because the saved settings cannot be read. Nothing starts by itself then. */
  settingsUnread?: boolean;
  onDismissSettingsProblem?: () => void;
  onSelectModel: (name: string) => void;
  startDownloads?: string[];
  arrivingModel?: FirstDownload;
  /** An engine install a local model's start began, shown in the same bar without blocking the composer. */
  engineInstall?: FirstDownload;
  seedPrompt?: string;
  onSeedUsed?: () => void;
  openSettingsOn?: SettingsTab;
}

/** Puts the keyboard on the start page's first entry, once the page has been drawn. */
function focusStartPage() {
  setTimeout(() => document.querySelector<HTMLElement>("[data-start-page] button:enabled")?.focus(), 0);
}

/* Primary desktop window coordinator managing sessions, runtime bridges and dock layouts. */
export default function AppShell({
  model,
  settings,
  onUpdateSettings,
  settingsProblem,
  settingsUnread = false,
  onDismissSettingsProblem,
  onSelectModel,
  startDownloads,
  arrivingModel,
  engineInstall,
  seedPrompt,
  onSeedUsed,
  openSettingsOn,
}: AppShellProps) {
  const t = useTranslator(settings.language);
  setUiLanguage(settings.language);

  const workspaces = useWorkspaces();
  useSmartMove(settings, settingsUnread, onUpdateSettings, workspaces.workspaces, workspaces.moveAcceptEdits);
  const [returning] = useState(() => returningTo(workspaces.activeId));
  const [selectedChatId, setSelectedChatId] = useState<string | null>(returning?.chatId ?? null);
  /** Why the last typed agent command was not sent. Cleared by the next send. */
  const [agentErrors, setAgentErrors] = useState<string[]>([]);
  const [openedAt] = useState(() => Date.now());
  const [viewMode, setViewMode] = useState<ViewMode>(returning?.view ?? "chat");
  useEffect(() => {
    logBreadcrumb(`screen:${viewMode}`);
  }, [viewMode]);
  const settingsOpen = viewMode === "settings";
  useEffect(() => (settingsOpen ? registerOverlay(wholeWindow) : undefined), [settingsOpen]);
  const settingsRef = useRef<HTMLDivElement>(null);
  useSettingsFocus(settingsOpen, settingsRef);
  // Read again on leaving settings, where an engine or a model may have been installed.
  const imageEngine = useImageEngine(viewMode);
  const [settingsRequest, setSettingsRequest] = useState<SettingsRequest>({
    tab: returning?.settingsTab ?? "general",
    id: 0,
  });
  const settingsTab = useRef(settingsRequest.tab);
  const [removingProjectId, setRemovingProjectId] = useState<string | null>(null);
  const [indexedWorkspaces, setIndexedWorkspaces] = useState<string[]>([]);
  // Installing or removing Chrome for Testing in Settings changes the agent's browser tools without a restart.
  const browserStatus = useBrowserDriver().status;
  const browserAvailable = browserDriverReady(browserStatus);
  useEffect(() => void refreshBrowserDriver(), []);
  const [skills, setSkills] = useState<InstalledSkill[]>([]);
  const [finishedChatId, setFinishedChatId] = useState<string | null>(null);
  const watchingRef = useRef<string | null>(null);
  /** The file open in the side panel, and the folder it is in: a project's, or `chat:<id>` for a chat's own. */
  const [canvas, setCanvas] = useState<{ workspaceId: string; path: string } | null>(returning?.canvas ?? null);

  const [sidebarOpen, setSidebarOpen] = useState(
    () => localStorage.getItem("draggy_sidebar_open") !== "false",
  );
  const [paletteOpen, setPaletteOpen] = useState(false);
  /** A project in Chat is being named from the search. The sidebar may be closed then, so the dialog is not its own. */
  const [namingProject, setNamingProject] = useState(false);
  /** Opened with the shortcut for commands, so every command is listed and not the recent chats. */
  const [paletteCommands, setPaletteCommands] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [paletteModels, setPaletteModels] = useState<{ name: string }[]>([]);

  // Refresh installed models when palette opens so choices stay current.
  useEffect(() => {
    if (!paletteOpen) return;
    let live = true;
    listInstalledModels()
      .then((models) => {
        if (live) setPaletteModels(models);
      })
      .catch(swallowed("app", "best effort, the screen works without it"));
    return () => {
      live = false;
    };
  }, [paletteOpen]);

  const toggleSidebar = useCallback(() => {
    setSidebarOpen((prev) => {
      const next = !prev;
      localStorage.setItem("draggy_sidebar_open", String(next));
      return next;
    });
  }, []);

  // The runtime is read once, when the window loads; a change takes effect after a reload.
  const [coreRuntime] = useState(() => settings.agentRuntime === "core" && Boolean(window.draggy?.agent));
  const store = useSessions(coreRuntime ? "core" : "web");
  useRecheckOnline();

  const [mode, setMode] = useState<AppMode>(() =>
    initialMode(localStorage.getItem(MODE_KEY), localStorage.getItem(ACTIVE_WORKSPACE_KEY)),
  );
  const projects = projectsOf(workspaces.workspaces);
  const chatProjects = useMemo(() => chatProjectsOf(workspaces.workspaces), [workspaces.workspaces]);
  const defaultWorkspace =
    workspaces.workspaces.find((one) => isDefault(one)) ?? fallbackWorkspace();

  const codeHome = mode === "code" && !isProject(workspaces.active);
  const active =
    mode === "code"
      ? codeHome
        ? defaultWorkspace
        : workspaces.active
      : isProject(workspaces.active)
        ? defaultWorkspace
        : workspaces.active;

  useEffect(() => {
    logBreadcrumb("workspace:switch", { workspace: active.id, mode });
  }, [active.id, mode]);

  const gitStatus = useGitStatus(active.id, active.rootPath ?? null);

  const closeCanvas = useCallback(() => setCanvas(null), []);
  const followCanvas = useCallback(
    (path: string) =>
      setCanvas((previous) => (previous ? { ...previous, path } : previous)),
    [],
  );

  const effectiveSettings = useMemo(
    () => resolveSettings(settingsForMode(settings, mode), active),
    [settings, mode, active],
  );
  const turnModel = mode === "code" ? effectiveSettings.modelName || model : model;

  const updateOffer = useUpdateOffer();

  const openSettings = useCallback<OpenSettings>((tab, target) => {
    setSettingsRequest((current) => ({ tab, target, id: current.id + 1 }));
    setViewMode("settings");
  }, []);

  const openUpdates = useCallback(() => openSettings("general", { setting: "settingsUpdates" }), [openSettings]);

  const closeSettings = useCallback(() => {
    setViewMode("chat");
  }, []);

  const [viewToast, setViewToast] = useState<string | { id: string; chatId: string; cleared: QueuedMessage[]; notes: string[] } | null>(null);
  // Stable, as the notice counts its time anew when this changes, and a running reply renders this often.
  const closeViewToast = useCallback(() => setViewToast(null), []);

  const [openedOn, setOpenedOn] = useState<SettingsTab | undefined>();
  if (openSettingsOn !== openedOn) {
    setOpenedOn(openSettingsOn);
    if (openSettingsOn) openSettings(openSettingsOn);
  }

  const updateSettings = useCallback(
    (patch: Partial<AppSettings>) => {
      const now = Date.now();
      onUpdateSettings((current) => ({
        ...current,
        ...patch,
        ...(patch.routines ? { routines: markChangedRoutines(current.routines, patch.routines, now) } : {}),
      }));
    },
    [onUpdateSettings],
  );

  // The chat on screen, for the changes made while it is open: they are saved with it.
  const [openChatId, setOpenChatId] = useState<string | null>(null);
  const rememberGeneration = useCallback(
    (change: Partial<Generation>) => {
      if (!openChatId) return;
      store.updateSession(openChatId, (session) => {
        const next = { ...session.generation, ...change };
        return sameGeneration(session.generation, next) ? session : { ...session, generation: next };
      });
    },
    [store, openChatId],
  );

  const patchFromComposer = useCallback(
    (patch: Partial<AppSettings>) => {
      const picked = patch.effort ? pickedEffort(settings.newChatStart, patch.effort) : {};
      updateSettings(patchForMode(mode, { ...patch, ...picked }));
      if (!patch.effort) return;
      levelPicked(turnModel, patch.effort);
      rememberGeneration(keptEffort(patch.effort));
    },
    [mode, turnModel, settings.newChatStart, updateSettings, rememberGeneration],
  );

  const selectModelHere = useCallback(
    (name: string) => {
      logBreadcrumb("model:switch", { mode, model: name });
      rememberGeneration({ model: name });
      if (mode === "chat") {
        onSelectModel(name);
        return;
      }

      // The model loads on the first message sent, never on a switch.
      updateSettings({ codeModel: name });
    },
    [mode, onSelectModel, updateSettings, rememberGeneration],
  );

  // Set on the chat, or kept waiting until its first message makes it. Its model is picked once, here.
  const pickPersona = (personaId: string) => {
    if (!openChatId) return;
    if (store.sessions.some((one) => one.id === openChatId)) rememberGeneration({ personaId });
    else setPendingPersona(openChatId, personaId);
    const wanted = settings.personas?.find((one) => one.id === personaId)?.model;
    if (!wanted) return;
    void (async () => {
      if (isRemote(wanted) || (await listInstalledModels()).some((entry) => entry.name === wanted)) selectModelHere(wanted);
    })().catch(swallowed("app", "the chat keeps the model in use"));
  };

  useEffect(() => {
    if (!window.draggy?.mcp) return;

    const api = window.draggy.mcp;

    const call = (
      serverId: string,
      toolName: string,
      args: Record<string, unknown>,
      correlationId?: string,
    ) => api.call(serverId, toolName, args, correlationId);

    const sync = (servers: McpServerState[]) => syncMcpTools(servers, call);

    const stopWatching = api.onState((state) => sync(state.servers));

    api
      .startEnabled()
      .then((result) => sync(result.servers ?? []))
      .catch(swallowed("app", "the main process already logged this call"));

    return () => {
      stopWatching();
      unregisterGroup("external");
    };
  }, []);

  const refreshLibraryReadiness = useCallback(() => {
    const library = window.draggy?.library;
    if (!library) return;

    library
      .list()
      .then((result) =>
        setIndexedWorkspaces((result?.sources ?? []).filter((source) => source.chunks > 0).map((source) => source.workspaceId ?? DEFAULT_WORKSPACE_ID)),
      )
      .catch(() => setIndexedWorkspaces([]));
  }, []);

  useEffect(refreshLibraryReadiness, [refreshLibraryReadiness, viewMode]);

  useEffect(() => {
    clearCustomCommands();
    if (!window.draggy?.files || !active.rootPath) return;
    const reload = () => void loadCustomCommands(active.id, active.rootPath);
    reload();
    // Files edited outside the app are picked up when the window is focused again.
    window.addEventListener("focus", reload);
    return () => window.removeEventListener("focus", reload);
  }, [active.id, active.rootPath]);

  useEffect(() => {
    const api = window.draggy?.skills;
    if (!api) return;

    let cancelled = false;

    api
      .list(active.id)
      .then((result) => {
        if (!cancelled) setSkills(skillsFor(result?.skills ?? [], mode));
      })
      .catch(swallowed("app", "the main process already logged this call"));

    return () => {
      cancelled = true;
    };
  }, [active.id, viewMode, mode]);

  const sandbox = useSandbox();
  useEffect(() => {
    void refreshSandbox();
  }, []);

  const [canElevate, setCanElevate] = useState(false);
  useEffect(() => {
    window.draggy
      ?.appInfo?.()
      .then((info) => setCanElevate(info.canElevate))
      .catch(swallowed("app", "the administrator tool is not offered"));
  }, []);

  const permissionMode = permissionModeOf(active);
  const environment: ToolEnvironment = {
    webMode: effectiveSettings.webMode,
    browserAvailable,
    browserActions: browserAvailable && effectiveSettings.browserActions !== false,
    browserAbsence: browserAbsence(browserStatus),
    drawingScripts: runsDrawingScripts(effectiveSettings),
    codeExecution: false,
    canRunCommands: mode === "code" && Boolean(window.draggy?.commands),
    commandSandbox: commandSandbox(sandbox.status, permissionMode === "auto", sandbox),
    sandboxNetwork: effectiveSettings.sandboxNetwork === true,
    sandboxTools: sandboxTools(sandbox.status),
    canElevate:
      mode === "code" && permissionMode === "auto" && Boolean(window.draggy?.commands) && canElevate,
    libraryReady: indexedWorkspaces.includes(active.id) && effectiveSettings.libraryEnabled,
    chatFolder: mode === "chat" && !active.rootPath && Boolean(window.draggy?.commands),
    hasFolder: Boolean(active.rootPath),
    memory: effectiveSettings.memoryEnabled !== false,
    projectRoot: active.rootPath ?? undefined,
    hasSkills: skills.length > 0,
    hasGit: Boolean(active.rootPath && gitStatus?.available && gitStatus.isRepo),
    imageReady: imageEngine.ready,
  };

  const projectRules = useMemo(
    () => ({ rules: rulesFor(settings.permissionRules, active, workspaces.workspaces), folder: active.rootPath ?? undefined }),
    [settings.permissionRules, active, workspaces.workspaces],
  );

  useApiBridge({ model, settings: settingsForMode(settings, "chat"), settingsUnread, t });

  // Proceeding out of plan mode sends only after the new mode has rendered, so the turn that
  // carries out the plan is not refused by the plan-mode permission it was approved from.
  const proceedChatRef = useRef<string | null>(null);

  const resolveRole = useRoleResolver(effectiveSettings, turnModel ?? "");
  const [notices] = useState(createAnswerNotices);
  const projectInstructions = (workspaceId: string) => chatProjects.find((one) => one.id === workspaceId)?.settings.instructions;
  const runs = useAgentRuns({
    model: turnModel,
    resolveRole,
    settings: effectiveSettings,
    projectInstructions,
    environment,
    workspaceId: active.id,
    permission: { mode: permissionMode, grants: active.grants, rules: projectRules.rules },
    projectModes: Object.fromEntries(workspaces.workspaces.map((one) => [one.id, permissionModeOf(one)])),
    onGrant: workspaces.addGrant,
    onFinished: (chatId, failed) => {
      notices.finished(chatId, failed);
      if (chatId === watchingRef.current) return;
      setFinishedChatId(chatId);
      setViewToast(null);
      setTimeout(() => setFinishedChatId((current) => (current === chatId ? null : current)), 8000);
    },
    t,
    getSession: store.getSession,
    loadChat: store.loadChat,
    addSession: store.addSession,
    updateSession: store.updateSession,
    patchActiveMessage: store.patchActiveMessage,
    core: coreRuntime
      ? { applyStored: store.applyStored, applyTurnPatch: store.applyTurnPatch, onSaveFailed: store.noteSaveFailed, onNotRead: store.noteNotRead }
      : undefined,
  });
  const runWorkspaces = useMemo(
    () => [defaultWorkspace, ...chatProjects, ...projects.filter((one) => one.id !== defaultWorkspace.id)],
    [defaultWorkspace, chatProjects, projects],
  );
  const background = useBackgroundChats({
    store,
    runs,
    workspaces: runWorkspaces,
    environment,
    indexedWorkspaces,
    settings,
    updateSettings,
    ready: store.hydrated && workspaces.ready && !settingsUnread,
    t,
  });
  useKeepAwake(settings.keepAwake && store.sessions.some((one) => one.isGenerating));
  useRemoteHost({
    store,
    runs,
    workspaces: runWorkspaces,
    setPermissionMode: workspaces.setPermissionMode,
    environment,
    indexedWorkspaces,
    settings,
    settingsUnread,
    updateSettings,
    model,
    selectChatModel: onSelectModel,
    ready: store.hydrated && workspaces.ready,
  });
  // Under "core" replies run in Rust, and the reloaded window finds them there.
  useUnfinished("reply", coreRuntime ? 0 : runs.running.length, runs.stopAll);
  useUnfinished("queuedFiles", !coreRuntime && Object.values(runs.queues).flat().some((message) => message.attachments?.length));
  // Read again when a reply starts or ends, which is when a model gets loaded.

  useEffect(() => {
    const chatId = proceedChatRef.current;
    if (!chatId || permissionMode === "plan") return;
    proceedChatRef.current = null;
    runs.send(chatId, t("planProceedPrompt"));
  }, [permissionMode, runs, t]);

  const exportFailed = (error: unknown) => {
    logSwallow("chat", error, "the export was not saved");
    store.setStorageWarning(t("exportFailed").replace("{reason}", () => backendError(error)));
  };

  const handleDeleteChat = useCallback(
    (e: React.MouseEvent, chatId: string) => {
      e.stopPropagation();
      runs.forget(chatId);
      store.deleteSession(chatId);
      forgetDraft(chatId);
      setSelectedChatId((current) => (current === chatId ? null : current));
    },
    [runs, store],
  );

  const openMemorySettings = useCallback(() => openSettings("memory"), [openSettings]);

  const [initNotice, setInitNotice] = useState<(InitializedMemory & { project: Workspace }) | null>(null);
  const closeInitNotice = useCallback(() => setInitNotice(null), []);

  // The project may no longer be the open one when this ends, so the notice keeps which one it was.
  const initProject = useCallback(async () => {
    if (!active.rootPath) return;
    setInitNotice(null);

    const answer = await initProjectMemory(active.id, active.rootPath, workspaceLabel(active, t));
    if (answer.success) return setInitNotice({ ...answer, project: active });
    const reason = backendError(answer.error);
    store.setStorageWarning(t("initNotWritten").replace("{name}", answer.name).replace("{reason}", () => reason).trim());
  }, [active, store, t]);

  const handleRevert = useCallback(
    async (checkpointId: number) => {
      const result = await window.draggy?.files?.revert(checkpointId);
      if (result?.success) return true;

      store.setStorageWarning(backendError(result?.error) || t("undoFailed"));
      return false;
    },
    [store, t],
  );

  /** The chat or page on screen, and what was last said there about a file that did not open. */
  const placeRef = useRef("");
  const fileProblemRef = useRef<string | null>(null);
  const { setStorageWarning } = store;
  const sayFileProblem = useCallback(
    (problem: string, from: string) => {
      if (from !== placeRef.current) return;
      fileProblemRef.current = problem;
      setStorageWarning(problem);
    },
    [setStorageWarning],
  );

  // The backend finds the project from the workspace; a refusal shows in the same notice as a failed undo.
  const openOutside = useCallback(
    async (path: string, workspaceId?: string) => {
      const from = placeRef.current;
      const answer = await window.draggy?.openFile?.(path, workspaceId ?? active.id);
      const problem = openFileProblem(t, path, answer);
      if (problem) sayFileProblem(problem, from);
    },
    [active.id, sayFileProblem, t],
  );

  // A chat for a project is started on its page, so everywhere else a new chat belongs to none.
  const { select: selectWorkspace } = workspaces;
  const inChatProject = isChatProject(active);
  const leaveChatProject = useCallback(() => {
    if (inChatProject) selectWorkspace(DEFAULT_WORKSPACE_ID);
  }, [inChatProject, selectWorkspace]);

  const handleNewChat = useCallback(() => {
    leaveChatProject();
    setSelectedChatId(generateId());
    setViewMode("chat");
    focusChatBox();
  }, [leaveChatProject]);

  const { showChat } = store;
  const toggleTemporaryChat = () => {
    if (store.getSession(selectedChatId ?? "")?.temporary) return handleNewChat();
    const id = generateId();
    // It is kept nowhere, so it belongs to no project in Chat either.
    leaveChatProject();
    store.addSession(newTemporaryChat(id, t("temporaryChat"), inChatProject ? DEFAULT_WORKSPACE_ID : active.id));
    setSelectedChatId(id);
  };
  const selectChat = useCallback((id: string) => {
    // Asked for before the screen is drawn, so the read runs meanwhile.
    void showChat(id);
    setSelectedChatId(id);
    setViewMode("chat");
  }, [showChat]);

  const clearSide = useCallback(
    (side: AppMode) => {
      const projectIds = new Set(projects.map((project) => project.id));
      const inSide = (session: ChatSession) => projectIds.has(workspaceIdOf(session)) === (side === "code");

      for (const session of store.sessions) {
        if (!inSide(session)) continue;
        runs.forget(session.id);
        forgetDraft(session.id);
      }
      store.deleteSessionsWhere(inSide);
      setSelectedChatId(null);
    },
    [runs, store, projects],
  );

  const enterMode = useCallback((next: AppMode) => {
    setMode(next);
    writeLocalStorage(MODE_KEY, next);
  }, []);

  // A run's own chat opens as it is; a gone chat becomes a new one with the question typed in.
  const followUpResearch = useCallback(
    (target: FollowUp) => {
      if (target.kind === "chat") return selectChat(target.id);
      updateDraft(draftKeyFor({ id: "", messages: [] }, "chat"), () => ({ text: target.draft }));
      enterMode("chat");
      handleNewChat();
    },
    [selectChat, enterMode, handleNewChat],
  );

  // Ending a turn can leave a run to resume, so the list is fetched again whenever the running set changes.
  const interrupted = useResumableResearch(runs.running.join());

  // A run's own chat carries it on; a gone chat becomes a new one.
  const resumeResearchRun = (run: RunSummary) => {
    const chatId = run.chatId && store.sessions.some((session) => session.id === run.chatId) ? run.chatId : null;
    const target = chatId ?? generateId();
    if (chatId) selectChat(chatId);
    else {
      enterMode("chat");
      selectChat(target);
    }
    runs.resumeResearch(target, run.id, t("researchResumeMessage").replace("{question}", run.question));
  };

  const handleSelectWorkspace = useCallback(
    (id: string) => {
      workspaces.select(id);
      const workspace = workspaces.workspaces.find((one) => one.id === id);
      if (isProject(workspace)) writeLocalStorage(LAST_PROJECT_KEY, id);
      enterMode(modeOf(workspace));
      // A project in Chat opens on its page, which is a chat with nothing sent yet.
      setSelectedChatId(isChatProject(workspace) ? generateId() : null);
      setViewMode("chat");
    },
    [workspaces, enterMode],
  );

  /** Makes a project and opens its page, or moves the chats into it that it was made for. Returns its id. */
  const handleNewChatProject = async (name: string, chats?: string[]): Promise<string | null> => {
    const withOpenChat = Boolean(currentChatId && chats?.includes(currentChatId));
    const made = await workspaces
      .addChatProject(name, chats !== undefined && !withOpenChat)
      .catch((error: unknown) => ({ workspace: undefined, error: error instanceof Error ? error.message : String(error) }));
    if (!made.workspace) {
      store.setStorageWarning(t("projectNotCreated").replace("{reason}", () => backendError(made.error) || t("databaseNoResult")));
      return null;
    }
    const { id } = made.workspace;
    if (chats) {
      for (const chat of chats) store.updateSession(chat, (session) => ({ ...session, workspaceId: id }));
      if (withOpenChat) setSelectedChatId(currentChatId);
      return id;
    }
    setSelectedChatId(generateId());
    setViewMode("chat");
    focusChatBox();
    return id;
  };

  const handleSwitchMode = useCallback(
    (next: AppMode) => {
      enterMode(next);
      const target = workspaceForMode(
        next,
        workspaces.workspaces,
        localStorage.getItem(LAST_PROJECT_KEY),
        workspaces.listed,
      );
      if (target) workspaces.select(target);
      setSelectedChatId(null);
      setViewMode("chat");
    },
    [workspaces, enterMode],
  );

  const addProject = useCallback(async () => {
    const created = await workspaces.addProject(settings.codePermissionMode);
    if (created) writeLocalStorage(LAST_PROJECT_KEY, created.id);
    return created;
  }, [workspaces, settings.codePermissionMode]);

  const handleNewProject = useCallback(async () => {
    const created = await addProject();
    if (!created) return;

    enterMode("code");
    setSelectedChatId(null);
    setViewMode("chat");
  }, [addProject, enterMode]);

  /** What the first row of the sidebar does, from its key and from the search: a new chat, or a project where Code has none. */
  const startNew = useCallback(() => {
    setPaletteOpen(false);
    setShortcutsOpen(false);
    if (codeHome) void handleNewProject();
    else handleNewChat();
  }, [codeHome, handleNewProject, handleNewChat]);

  // Global hotkeys for palette, shortcuts, sidebar, new session and settings.
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (!modHeld(e) || e.altKey) return;

      if ((e.key.toLowerCase() === "k" && !e.shiftKey) || (e.key.toLowerCase() === "p" && e.shiftKey)) {
        e.preventDefault();
        setPaletteCommands(e.shiftKey);
        setPaletteOpen((prev) => !prev);
      } else if (e.key === "/" && !e.shiftKey) {
        e.preventDefault();
        setShortcutsOpen((prev) => !prev);
      } else if (e.key.toLowerCase() === "b" && !e.shiftKey) {
        e.preventDefault();
        toggleSidebar();
      } else if (e.key.toLowerCase() === "n" && !e.shiftKey) {
        e.preventDefault();
        if (!e.repeat) startNew();
      } else if (e.key === "," && !e.shiftKey) {
        e.preventDefault();
        // Settings would open behind a dialog, out of sight and with the dialog still holding the keys.
        if (!topModal()) openSettings("general");
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [toggleSidebar, startNew, openSettings]);

  const openChat = useCallback(
    (id: string) => {
      const workspaceId = workspaceOfChat(store.sessions, id);
      const workspace = workspaces.workspaces.find((one) => one.id === workspaceId);

      if (workspace && workspace.id !== workspaces.active.id) {
        workspaces.select(workspace.id);
        if (isProject(workspace)) writeLocalStorage(LAST_PROJECT_KEY, workspace.id);
      }
      if (workspace) enterMode(modeOf(workspace));

      selectChat(id);
    },
    [store.sessions, workspaces, enterMode, selectChat],
  );

  useAnswerNotices(notices, {
    enabled: settings.answerNotices !== false,
    running: runs.running,
    sessions: store.sessions,
    isRoutineRun: (chatId) => settings.routines.some((routine) => routine.lastChatId === chatId && routine.lastStatus === "running"),
    goesOn: (chatId, failed) => Boolean(runs.isRunning?.(chatId) || (!failed && runs.getQueues?.()[chatId]?.length)),
    openChat,
    t,
  });

  const removeProject = useCallback(
    async (id: string) => {
      for (const session of sessionsIn(store.sessions, id)) runs.forget(session.id);

      // Its chats go first, so no save of theirs can land after the database drops them.
      const forgotten = await store.forgetWorkspace(id);
      const { removed, error } = await workspaces
        .remove(id)
        .catch((failure: unknown) => ({ removed: false, error: failure instanceof Error ? failure.message : String(failure) }));
      for (const session of forgotten) {
        if (removed) {
          forgetDraft(session.id);
          forgetOpenEdits(session.id);
          forgetFileTabs(`chat:${session.id}`);
        } else store.addSession(session);
      }
      if (removed) {
        forgetFileTabs(id);
        chatsDeleted(forgotten.map((session) => session.id));
      }
      if (!removed) {
        store.setStorageWarning(t("projectNotRemoved").replace("{reason}", () => backendError(error) || t("databaseNoResult")));
      }
      setSelectedChatId(null);
    },
    [workspaces, store, runs, t],
  );

  /** Puts a chat into a project in Chat, or back among the others. The open chat takes the screen along. */
  const moveChat = (chatId: string, projectId: string | null) => {
    const workspaceId = projectId ?? DEFAULT_WORKSPACE_ID;
    // Until a chat is picked the newest one is shown, and a chat that comes or goes could be that one.
    setSelectedChatId(currentChatId);
    store.updateSession(chatId, (session) => ({ ...session, workspaceId }));
    if (chatId === currentChatId) workspaces.select(workspaceId);
  };

  /** Deletes a project in Chat. Its chats go back among the others first, so a failure part-way loses none. */
  const deleteChatProject = async (id: string, withChats: boolean) => {
    const chats = sessionsIn(store.sessions, id).map((session) => session.id);
    // The chats that come back may be newer than the one on screen, which stays.
    if (active.id !== id) setSelectedChatId(currentChatId);
    const place = (workspaceId: string) => chats.forEach((chat) => store.updateSession(chat, (session) => ({ ...session, workspaceId })));
    place(DEFAULT_WORKSPACE_ID);
    await store.saved();
    const { removed, error } = await workspaces
      .remove(id)
      .catch((failure: unknown) => ({ removed: false, error: failure instanceof Error ? failure.message : String(failure) }));
    if (!removed) {
      place(id);
      store.setStorageWarning(t("projectNotRemoved").replace("{reason}", () => backendError(error) || t("databaseNoResult")));
      return;
    }
    onUpdateSettings((current) => ({
      ...current,
      routines: current.routines.map((routine) => (routine.workspaceId === id ? { ...routine, workspaceId: DEFAULT_WORKSPACE_ID } : routine)),
    }));
    if (!withChats) return;
    for (const chat of chats) {
      runs.forget(chat);
      forgetDraft(chat);
    }
    store.deleteSessionsWhere((session) => chats.includes(session.id));
    if (currentChatId && chats.includes(currentChatId)) setSelectedChatId(null);
  };

  const handleRemoveWorkspace = useCallback((id: string) => setRemovingProjectId(id), []);

  const handleNewTask = useCallback(
    async (parentId: string) => {
      const made = await workspaces
        .addTask(parentId)
        .catch((error: unknown) => ({ workspace: undefined, error: error instanceof Error ? error.message : String(error) }));
      if (!made.workspace) {
        setViewToast(backendError(made.error) || t("worktreeFailed"));
        return;
      }
      const taskId = made.workspace.id;
      onUpdateSettings((current) => ({ ...current, hookTrust: trustForTask(current.hookTrust, parentId, taskId) }));
      writeLocalStorage(LAST_PROJECT_KEY, taskId);
      enterMode("code");
      setSelectedChatId(null);
      setViewMode("chat");
    },
    [workspaces, enterMode, onUpdateSettings, t],
  );

  /** Set when the open project is a task worktree. */
  const activeTask = active.settings.worktree ?? null;

  const visibleSessions = useMemo(
    () => sessionsIn(store.sessions, active.id),
    [store.sessions, active.id],
  );

  // The sidebar lists every project's sessions in Code, so a folder you are not in still shows its chats.
  // Chat lists the sessions that sit in no project.
  const sidebarSessions = useMemo(() => {
    const projectIds = new Set(projects.map((project) => project.id));
    return store.sessions.filter((session) => !session.temporary && projectIds.has(workspaceIdOf(session)) === (mode === "code"));
  }, [store.sessions, projects, mode]);

  const blankChatId = `blank-${active.id}`;

  // A chat of another project would get the messages typed here without being on screen.
  // Until the list of projects is read, `active` only stands in for the one that opens.
  const selected = store.sessions.find((session) => session.id === selectedChatId);
  const elsewhere = selected !== undefined && ![active.id, workspaces.activeId].includes(workspaceIdOf(selected));

  // A model added to a server is in the menu once the app or a new chat is open, without a visit to the settings.
  const newChatId = selected && !selected.temporary ? null : selectedChatId;
  useEffect(refreshModels, []);
  useEffect(() => {
    if (newChatId) refreshModels();
  }, [newChatId]);

  const currentChatId = store.hydrated
    ? ((elsewhere ? null : selectedChatId) ?? visibleSessions[0]?.id ?? blankChatId)
    : selectedChatId;

  /** Calls `send` with the agent a typed line runs, or shows why that agent cannot run. */
  const withAgent = (typedText: string | undefined, send: (agent: AgentTurn | undefined) => void) => {
    const canUse = async (name: string) => isRemote(name) || (await listInstalledModels()).some((entry) => entry.name === name);
    void startAgentSend(typedText, getCustomCommands(), permissionMode, canUse, allToolNames(), send).then(setAgentErrors, (error: unknown) =>
      setAgentErrors([String(error)]),
    );
  };

  // Leaving a temporary chat is the end of it.
  useEffect(() => {
    for (const session of store.sessions) {
      if (!session.temporary || session.id === currentChatId) continue;
      runs.forget(session.id);
      store.deleteSession(session.id);
      forgetDraft(session.id);
    }
  }, [currentChatId, runs, store]);

  /** Hands a typed message on. It comes back to the message box when its chat turns out to be unreadable. */
  const sendTyped = (chatId: string, text: string, files: Attachment[] | undefined, send: () => void) => {
    const unread = store.getSession(chatId)?.unloaded;
    send();
    // The same read the message waits for.
    if (unread) void store.loadChat(chatId).then((chat) => chat ?? returnToDraft(chatId, text, files));
  };

  useUnsentVideos(runs.queues);
  const measureConversation = runs.measure;
  const queueChatId = currentChatId ?? null;
  const clearedCount = viewToast && typeof viewToast !== "string" ? viewToast.cleared.length + viewToast.notes.length : 0;
  const composerQueue: ComposerQueue | undefined = queueChatId
    ? {
        chatId: queueChatId,
        running: runs.running.includes(queueChatId),
        queue: runs.queues[queueChatId] ?? [],
        pendingSteers: runs.pendingSteers[queueChatId] ?? [],
        enqueue: (content, attachments, typedText) =>
          withAgent(typedText, (agent) =>
            sendTyped(queueChatId, typedText ?? content, attachments, () => runs.enqueue(queueChatId, content, attachments, typedText, agent)),
          ),
        steer: (content) => sendTyped(queueChatId, content, undefined, () => runs.steer(queueChatId, content)),
        unsteer: (index) => runs.unsteer(queueChatId, index),
        sendNow: (content, attachments, typedText) =>
          withAgent(typedText, (agent) =>
            sendTyped(queueChatId, typedText ?? content, attachments, () => runs.sendNow(queueChatId, content, attachments, typedText, agent)),
          ),
        editQueued: (id, content, typedText) => withAgent(typedText, (agent) => runs.editQueued(queueChatId, id, content, typedText, agent)),
        removeQueued: (id) => runs.removeQueued(queueChatId, id),
        onCleared: (cleared, notes) => {
          setFinishedChatId(null);
          setViewToast({ id: generateId(), chatId: queueChatId, cleared, notes });
        },
        moveQueued: (id, offset) => runs.moveQueued(queueChatId, id, offset),
        sendQueuedNow: (id) => runs.sendQueuedNow(queueChatId, id),
      }
    : undefined;
  const measureContext = useCallback(
    (
      draft: string,
      attachments: Attachment[],
      options: { signal: AbortSignal; allowLoad: boolean },
    ) =>
      currentChatId
        ? measureConversation(currentChatId, draft, attachments, options)
        : Promise.resolve(null),
    [measureConversation, currentChatId],
  );

  useEffect(() => {
    watchingRef.current = viewMode === "chat" ? currentChatId : null;
  });

  const { regenerate, switchVersion } = runs;
  const chatId = currentChatId ?? "";

  const currentSession = visibleSessions.find((s) => s.id === currentChatId);
  useChatNames({
    chatId: currentChatId,
    model: turnModel ?? "",
    sessions: store.sessions,
    running: runs.running,
    enabled: settings.nameChats !== false,
    turnBaseOf: runs.turnBaseOf,
    updateSession: store.updateSession,
    t,
  });
  // A chat that holds an interrupted research run offers to resume it, unless a turn is already running there.
  const chatResumable = currentChatId && !runs.running.includes(currentChatId) ? interrupted.runs.find((run) => run.chatId === currentChatId) : undefined;
  const preview = currentChatId ? store.previews.get(currentChatId) : undefined;
  const chatNotice = currentChatId && preview?.problem ? (
    <ChatUnreadBanner reason={preview.problem} onRetry={() => void store.showChat(currentChatId)} t={t} />
  ) : chatResumable ? (
    <ResearchResumeBanner run={chatResumable} onResume={() => resumeResearchRun(chatResumable)} onDiscard={() => interrupted.discard(chatResumable.id)} t={t} />
  ) : undefined;
  const siteQuestions = useSiteQuestions();
  useVmBoot({
    commands: environment.commandSandbox,
    runsCommands: Boolean((environment.hasFolder && environment.canRunCommands) || (environment.chatFolder && currentSession && !currentSession.temporary)),
    workspaceId: active.id,
    chatId: currentSession?.id,
    chatFolder: Boolean(environment.chatFolder),
    network: effectiveSettings.sandboxNetwork === true,
  });

  const onRegenerateChat = useCallback(
    (idx: number) => {
      if (chatId) regenerate(chatId, idx);
    },
    [chatId, regenerate],
  );
  const onSwitchVersionChat = useCallback(
    (mIdx: number, vIdx: number) => {
      const session = chatId ? store.getSession(chatId) : undefined;
      if (!session || !canSwitchVersions(session)) return;
      switchVersion(chatId, mIdx, vIdx);
    },
    [chatId, store, switchVersion],
  );
  const onForkChat = useCallback(
    (index: number) => {
      const session = chatId ? store.getSession(chatId) : undefined;
      if (!session) return;
      const newId = generateId();
      const title = t("forkTitle").replace("{title}", session.title);
      const fork = forkAt(session, index, newId, title, generateId);
      if (!fork) return;
      const draft = fork.draft;
      if (draft !== undefined) updateDraft(draftKeyFor(fork.session, "chat"), () => ({ text: draft }));
      store.addSession({ ...fork.session, workspaceId: fork.session.workspaceId ?? active.id });
      selectChat(newId);
    },
    [chatId, store, active.id, selectChat, t],
  );
  const [rewind, setRewind] = useState<(RewindRequest & { chatId: string }) | null>(null);
  // Undefined while closed, null while models are being picked.
  const [compare, setCompare] = useState<CompareEntry[] | null | undefined>(undefined);
  useShownChats(store, [...(currentChatId ? [currentChatId] : []), ...(compare ?? []).map((entry) => entry.chatId)]);
  // Not a useCallback: `environment` is rebuilt on every render.
  const onStartCompare = async (models: string[], prompt: string) => {
    const from = chatId ? await store.loadChat(chatId) : undefined;
    // Thrown so the page lets the user try again.
    if (!from && chatId && store.getSession(chatId)) throw new Error("the chat could not be read");
    const entries = startCompare({
      from,
      workspaceId: active.id,
      environment,
      models,
      prompt,
      rules: projectRules.rules,
      label: modelLabel,
      newId: generateId,
      addSession: store.addSession,
      runs,
    });
    setCompare(entries);
  };
  const onContinueCompare = useCallback(
    (entry: CompareEntry) => {
      // The chat saved its model, which opening it puts back on screen.
      selectChat(entry.chatId);
      setCompare(undefined);
    },
    [selectChat],
  );
  const onRewindChat = useCallback(
    (index: number) => {
      const session = chatId ? store.getSession(chatId) : undefined;
      if (chatId && session && !session.isGenerating) setRewind({ chatId, messages: () => store.getSession(chatId)?.messages ?? [], index });
    },
    [chatId, store],
  );
  // Saving an edit is a rewind to that message that sends the new wording once the files are back.
  const onEditMessageChat = useCallback(
    (mIdx: number, content: string) => {
      if (chatId) setRewind({ chatId, messages: () => store.getSession(chatId)?.messages ?? [], index: mIdx, edit: content });
    },
    [chatId, store],
  );

  if (openChatId !== currentChatId) setOpenChatId(currentChatId);

  // A file that did not open concerns the chat its link is in, so the message goes when that chat is left.
  useEffect(() => {
    placeRef.current = `${viewMode} ${currentChatId}`;
    return () => setStorageWarning((shown) => (shown === fileProblemRef.current ? null : shown));
  }, [viewMode, currentChatId, setStorageWarning]);

  useChatGeneration({
    ready: store.hydrated && viewMode === "chat",
    chatId: currentChatId,
    session: currentSession,
    mode,
    allowMaxInChat: settings.allowMaxInChat,
    effort: effectiveSettings.effort,
    startEffort: effectiveSettings.defaultEffort,
    model: turnModel,
    canUseModel: async (name) => isRemote(name) || (await listInstalledModels()).some((entry) => entry.name === name),
    applyEffort: (effort) => updateSettings(patchForMode(mode, { effort })),
    applyModel: (name) => (mode === "chat" ? onSelectModel(name) : updateSettings({ codeModel: name })),
    save: (id, saved) => {
      // No limits turned on before the chat's first message is kept with the chat once it exists.
      const generation = { ...saved, ...takePendingNoLimits(id), ...takePendingPersona(id), ...takePendingPreset(id) };
      store.updateSession(id, (session) => (sameGeneration(session.generation, generation) ? session : { ...session, generation }));
    },
  });

  usePendingPreset();
  const preset = currentChatId ? presetIdOf(currentChatId, currentSession) : undefined;
  const selectPreset = (id: string | undefined) => {
    if (currentSession) rememberGeneration({ preset: id });
    else if (currentChatId) setPendingPreset(currentChatId, id);
  };

  const noLimits = useNoLimits({
    chatId: currentChatId ?? null,
    session: currentSession,
    model: turnModel,
    warned: Boolean(settings.noLimitsWarned),
    onWarned: () => updateSettings({ noLimitsWarned: true }),
    selectModel: selectModelHere,
    remember: rememberGeneration,
    t,
  });

  /** A finished spoken turn, kept in the chat Talk is a view of. The first one starts the chat. */
  const handleTalkTurn = useCallback(
    (turn: Utterance) => {
      if (!currentChatId) return;
      const message: Message = { id: generateId(), role: turn.role, content: turn.text };
      // Under "core" Rust keeps the chat, so the message goes through it.
      if (runs.appendMessage) {
        runs.appendMessage(currentChatId, message, titleFromContent(turn.text, t("newDiscussion")));
        return;
      }
      if (!store.getSession(currentChatId)) {
        store.addSession({
          id: currentChatId,
          workspaceId: active.id,
          title: titleFromContent(turn.text, t("newDiscussion")),
          messages: [message],
          updatedAt: Date.now(),
          isGenerating: false,
        });
        return;
      }
      store.updateSession(currentChatId, (session) => ({
        ...session,
        messages: [...session.messages, message],
        updatedAt: Date.now(),
      }));
    },
    [active.id, currentChatId, runs, store, t],
  );

  const transcriptView = viewOf(settings.transcriptView, currentSession);
  // Panes live beside the transcript: not in Settings or other pages, and diff and plan only in Code.
  const panesUsable = viewMode === "chat";
  const codePanes = panesUsable && mode === "code";
  const canChangeView = viewMode === "chat";
  // Every pick of a view counts, the one already shown included, so open rows follow it again.
  const [viewRevision, setViewRevision] = useState(0);
  const setTranscriptView = useCallback(
    (view: TranscriptView) => {
      setViewRevision((count) => count + 1);
      updateSettings({ transcriptView: view });
    },
    [updateSettings],
  );

  // Ctrl+O steps through Normal, Thinking and Verbose for every chat.
  useEffect(() => {
    if (!canChangeView) return;
    const handleKeyDown = (e: KeyboardEvent) => {
      if (!modHeld(e) || e.altKey || e.shiftKey || e.key.toLowerCase() !== "o") return;
      e.preventDefault();
      const next = nextView(transcriptView);
      setTranscriptView(next);
      setViewToast(`${t("viewMode")}: ${t(TRANSCRIPT_VIEW_LABEL[next])}`);
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [canChangeView, transcriptView, setTranscriptView, t]);

  // Ctrl+Tab goes to the next most recent session of this mode, Ctrl+Shift+Tab back.
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (!e.ctrlKey || e.altKey || e.metaKey || !isTab(e)) return;
      const recent = [...visibleSessions].sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
      if (recent.length < 2) return;
      e.preventDefault();
      const index = recent.findIndex((s) => s.id === currentChatId);
      const next = recent[(index + (e.shiftKey ? -1 : 1) + recent.length) % recent.length];
      selectChat(next.id);
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [visibleSessions, currentChatId, selectChat]);
  const runningHere = runningInMode(runs.running, store.sessions, workspaces.workspaces, mode);
  const hasPlan = Boolean(currentSession?.plan && currentSession.plan.length > 0);

  // A chat with no project keeps its files in its own folder; the dock reads it as the `chat:<id>` workspace.
  const [chatFiles, setChatFiles] = useState<{ chatId: string; path: string } | null>(null);
  const chatFilesHere = chatFiles && chatFiles.chatId === currentChatId ? chatFiles : null;
  const dockWorkspaceId = chatFilesHere && !active.rootPath ? `chat:${chatFilesHere.chatId}` : active.id;
  const dockRootPath = chatFilesHere && !active.rootPath ? chatFilesHere.path : active.rootPath;

  const canvasPath = canvas && canvas.workspaceId === dockWorkspaceId ? canvas.path : null;

  const {
    setTreeOpen,
    rightPaneWidth,
    dockAbove,
    observeWorkArea,
    paneResize,
  } = useShellLayout({ canvasPath, initialRightPaneWidth: returning?.dockWidth });

  // The panes someone picks are open in every chat and after a restart, and so is the choice to hide the sidebar.
  const openPanes = settings.openPanes;
  const rememberOpen = useCallback(
    (pane: ViewPane) => onUpdateSettings((current) => ({ ...current, openPanes: rememberPane(current.openPanes ?? [], pane), dockHidden: false })),
    [onUpdateSettings],
  );
  const forgetOpen = useCallback(
    (closed: ViewPane[]) =>
      onUpdateSettings((current) =>
        current.openPanes?.some((pane) => closed.includes(pane))
          ? { ...current, openPanes: current.openPanes.filter((pane) => !closed.includes(pane)) }
          : current,
      ),
    [onUpdateSettings],
  );

  // Chats where the app or a clicked link opened something while the sidebar was hidden: it shows there alone.
  const [shownHere, setShownHere] = useState<readonly string[]>([]);
  const dockHidden = Boolean(settings.dockHidden) && !(currentChatId && shownHere.includes(currentChatId));

  const [dockLayoutsByChat, setDockLayoutsByChat] = useState<Record<string, DockLayout>>(returning?.docks ?? {});
  useEffect(() =>
    providePlace(() => ({
      workspaceId: workspaces.activeId,
      chatId: currentChatId,
      // Talk opens the microphone by itself, which nobody asked for after a reload.
      view: viewMode === "talk" ? "chat" : viewMode,
      settingsTab: settingsTab.current,
      docks: dockLayoutsByChat,
      dockWidth: rightPaneWidth,
      canvas,
    })),
  );

  const currentDockLayout = useMemo<DockLayout>(() => {
    const stored =
      currentSession?.dock ??
      (currentChatId ? dockLayoutsByChat[currentChatId] : undefined);
    const saved = stored ? migrateFilePane(stored) : undefined;
    let base =
      saved ??
      createDefaultDockLayout({
        file: canvasPath,
        width: rightPaneWidth,
      });
    if (canvasPath && !base.panes.includes(filePane(canvasPath))) {
      base = openFilePane(base, canvasPath);
    } else if (canvasPath && base.file !== canvasPath) {
      base = { ...base, file: canvasPath };
    }
    const canShow = (pane: ViewPane) =>
      pane === "browser" || (pane === "files" ? Boolean(dockRootPath) : mode === "code" && (pane !== "plan" || hasPlan));
    return { ...withRememberedPanes(base, openPanes ?? [], canShow), width: rightPaneWidth, hidden: dockHidden };
  }, [
    currentSession?.dock,
    currentChatId,
    dockLayoutsByChat,
    canvasPath,
    rightPaneWidth,
    openPanes,
    dockHidden,
    dockRootPath,
    mode,
    hasPlan,
  ]);

  const saveDockLayout = useCallback(
    (next: DockLayout) => {
      if (!currentChatId) return;
      setDockLayoutsByChat((prev) => ({ ...prev, [currentChatId]: next }));
      store.updateSession(currentChatId, (s) => ({ ...s, dock: next }));
    },
    [currentChatId, store],
  );

  /** Saves a layout someone or the app changed. A pane missing from it was closed, so it is forgotten too. */
  const updateDockLayout = useCallback(
    (next: DockLayout) => {
      saveDockLayout(next);
      if (currentChatId && currentDockLayout.hidden && !next.hidden) setShownHere((chats) => [...chats, currentChatId]);
      const closed = closedPanes(currentDockLayout, next);
      if (closed.length) forgetOpen(closed);
      // However the Browser pane closes, the agent's browser closes with it.
      if (currentDockLayout.panes.includes("browser") && !next.panes.includes("browser")) {
        void window.draggy?.browserPane?.closed().catch(swallowed("browser", "main already logged the pane close"));
      }
    },
    [currentChatId, currentDockLayout, forgetOpen, saveDockLayout],
  );

  /** Opens a pane someone picked, here and in every other chat. */
  const pickPane = useCallback(
    (pane: Exclude<ViewPane, "terminal">) => {
      updateDockLayout(openPane(currentDockLayout, pane));
      rememberOpen(pane);
    },
    [currentDockLayout, rememberOpen, updateDockLayout],
  );

  const { restored: fileTabsBack, waitsFor: filesWaitFor } = useFileTabs({
    workspaceId: dockWorkspaceId,
    chatId: currentChatId,
    hasFolder: Boolean(dockRootPath),
    ready: store.hydrated && workspaces.listed && Boolean(currentChatId),
    started: !returning,
    temporary: Boolean(currentSession?.temporary),
    layout: currentDockLayout,
    onRestore: (files, front) => {
      const shown = front ?? files.at(-1);
      if (shown) setCanvas({ workspaceId: dockWorkspaceId, path: shown });
      saveDockLayout(withFileTabs(currentDockLayout, files, front));
    },
  });

  const dockUsable = panesUsable && !codeHome;
  const dockOpen = dockUsable && isDockOpen(currentDockLayout);
  const chatCovered =
    settingsOpen || (dockOpen && currentDockLayout.active !== null && isPaneMaximized(currentDockLayout, currentDockLayout.active));
  const hideDock = useCallback(() => {
    updateSettings({ dockHidden: true });
    setShownHere([]);
    // The open file would add its tab in the project's next chat. The tab saved here keeps it.
    updateDockLayout(currentDockLayout);
    closeCanvas();
  }, [closeCanvas, currentDockLayout, updateDockLayout, updateSettings]);

  const openStartPage = useCallback(() => {
    updateSettings({ dockHidden: false });
    updateDockLayout(openPane(currentDockLayout, "start"));
    focusStartPage();
  }, [currentDockLayout, updateDockLayout, updateSettings]);
  const toggleDock = useCallback(() => {
    if (dockOpen) return hideDock();
    // A remembered terminal has no tab until the sidebar shows, which is when its shell starts.
    const startsShell = dockHidden && Boolean(openPanes?.includes("terminal")) && Boolean(active.rootPath);
    if (!currentDockLayout.panes.length && !startsShell) return openStartPage();
    updateSettings({ dockHidden: false });
    if (currentDockLayout.active === "start") focusStartPage();
  }, [dockOpen, hideDock, dockHidden, openPanes, active.rootPath, currentDockLayout, openStartPage, updateSettings]);

  // Mod+J shows and hides the right sidebar, keeping its tabs. The key is taken even where there is none to show,
  // since a web view has a use of its own for it, such as its downloads.
  useEffect(() => {
    const handleDockKey = (event: KeyboardEvent) => {
      if (!modHeld(event) || event.altKey || event.shiftKey || letterKey(event) !== "j") return;
      event.preventDefault();
      if (event.repeat || !dockUsable || topModal()) return;
      const wasInside = document.activeElement?.closest("[data-region=dock]");
      toggleDock();
      // The focused control goes with the sidebar, and the keys would be left with nothing.
      if (wasInside) focusChatBox();
    };
    window.addEventListener("keydown", handleDockKey);
    return () => window.removeEventListener("keydown", handleDockKey);
  }, [dockUsable, toggleDock]);

  // Opens the plan pane once when a plan first appears, so the user can close it afterwards.
  const prevPlan = useRef({ chat: currentChatId, has: hasPlan });
  useEffect(() => {
    const prev = prevPlan.current;
    prevPlan.current = { chat: currentChatId, has: hasPlan };
    if (prev.chat === currentChatId && !prev.has && hasPlan && currentDockLayout.active !== "plan") {
      updateDockLayout(keepWithChat(openPane(currentDockLayout, "plan"), "plan"));
    }
  }, [currentChatId, hasPlan, currentDockLayout, updateDockLayout]);

  // F6 cycles between regions: sidebar, transcript, composer, dock.
  useEffect(() => {
    const handleF6 = (e: KeyboardEvent) => {
      if (e.key !== "F6") return;
      e.preventDefault();
      const regions = ["sidebar", "transcript", "composer", "dock"]
        .map((r) => document.querySelector<HTMLElement>(`[data-region="${r}"]`))
        .filter((el): el is HTMLElement => Boolean(el && el.offsetParent !== null && !el.closest("[inert]")));

      if (regions.length === 0) return;
      const activeEl = document.activeElement;
      const currentIndex = regions.findIndex((r) => r.contains(activeEl));
      const delta = e.shiftKey ? -1 : 1;
      const nextIndex = (currentIndex + delta + regions.length) % regions.length;
      const nextRegion = regions[nextIndex];
      const focusTarget =
        nextRegion.querySelector<HTMLElement>("input, textarea, button, [tabindex='0']") ?? nextRegion;
      focusTarget.focus();
    };
    window.addEventListener("keydown", handleF6);
    return () => window.removeEventListener("keydown", handleF6);
  }, []);

  const handleOpenDiff = useCallback(
    (filePath?: string) => {
      // One file's changes, opened from a reply, are for this chat. The Diff pane itself is a pick.
      if (!filePath) return pickPane("diff");
      updateDockLayout(keepWithChat(openPane(currentDockLayout, "diff", { diffFile: filePath, file: filePath }), "diff"));
    },
    [currentDockLayout, pickPane, updateDockLayout],
  );

  const [filesAsked, setFilesAsked] = useState(false);
  const handleOpenFiles = useCallback(async () => {
    if (!workspaces.listed) return setFilesAsked(true);
    if (active.rootPath) {
      pickPane("files");
      return;
    }
    if (mode === "chat" && currentChatId && window.draggy?.chats?.folder) {
      const folder = await window.draggy.chats.folder(currentChatId, false);
      if (folder?.success && folder.path) {
        setChatFiles({ chatId: currentChatId, path: folder.path });
        pickPane("files");
        return;
      }
    }
    setViewMode("files");
  }, [active.rootPath, workspaces.listed, currentChatId, mode, pickPane]);

  // The remembered Files pane and the tab of a file need the folder of each chat that has no project.
  const hasFileTab = currentDockLayout.panes.some((pane) => filePathOf(pane) !== null);
  const wantsChatFiles = (Boolean(openPanes?.includes("files")) || hasFileTab || Boolean(filesWaitFor)) && panesUsable && mode === "chat" && !active.rootPath && !chatFilesHere;
  useEffect(() => {
    if (!wantsChatFiles || !currentChatId) return;
    let live = true;
    window.draggy?.chats
      ?.folder(currentChatId, false)
      .then((folder) => {
        if (live && folder?.success && folder.path) setChatFiles({ chatId: currentChatId, path: folder.path });
      })
      .catch(swallowed("app", "the chat opens without its Files pane"));
    return () => {
      live = false;
    };
  }, [wantsChatFiles, currentChatId]);

  // Files asked for before the projects were listed open once they are.
  useEffect(() => {
    if (!filesAsked || !workspaces.listed) return;
    setFilesAsked(false);
    void handleOpenFiles();
  }, [filesAsked, workspaces.listed, handleOpenFiles]);

  const handleOpenFile = useCallback(
    (path: string) => {
      setCanvas({ workspaceId: dockWorkspaceId, path });
      updateDockLayout(openFilePane(currentDockLayout, path));
    },
    [dockWorkspaceId, currentDockLayout, updateDockLayout],
  );

  // A link in an answer that names a file: a project's opens in its pane, any other in its own program.
  const openFileLink = useCallback(
    async (path: string) => {
      const from = placeRef.current;
      const inProject = active.rootPath ? await window.draggy?.files.read(active.id, path) : undefined;
      if (inProject?.success) {
        handleOpenFile(inProject.path ?? path);
        return;
      }
      const opened = await window.draggy?.openFile?.(path, active.rootPath ? active.id : `chat:${currentChatId}`);
      if (!opened?.success) sayFileProblem(fileLinkProblem(t, path), from);
    },
    [active.id, active.rootPath, currentChatId, handleOpenFile, sayFileProblem, t],
  );
  useEffect(() => provideFileLinkOpener((path) => void openFileLink(path)), [openFileLink]);

  /** The same for a picture, a video or a sound. It is made anew for each chat, so a late answer knows where it was asked. */
  const sayMediaProblem = useCallback(
    (problem: string) => sayFileProblem(problem, `${viewMode} ${currentChatId}`),
    [currentChatId, sayFileProblem, viewMode],
  );

  const handleOpenBrowser = useCallback(() => pickPane("browser"), [pickPane]);

  // Each shell is a dock tab. A Run button in a code block also lands here, with a command for a prompt.
  const { openShell, restoreShell } = useShellTabs({
    workspaceId: active.id,
    defaultShell: settings.defaultShell || undefined,
    layout: currentDockLayout,
    onLayoutChange: updateDockLayout,
    onMessage: setViewToast,
    onDefaultShellGone: () => updateSettings({ defaultShell: "" }),
    t,
  });

  const handleOpenTerminal = useCallback(async () => {
    if (await openShell()) rememberOpen("terminal");
  }, [openShell, rememberOpen]);

  // A remembered terminal needs a shell. One that cannot start is forgotten, or every chat would say so again.
  const wantsShell =
    fileTabsBack &&
    Boolean(openPanes?.includes("terminal")) &&
    panesUsable &&
    !dockHidden &&
    Boolean(active.rootPath) &&
    Boolean(currentChatId) &&
    !currentDockLayout.panes.some((pane) => viewPaneOf(pane) === "terminal");
  const shellInFront = openPanes?.at(-1) === "terminal";
  useEffect(() => {
    if (!wantsShell) return;
    void restoreShell(shellInFront).then((id) => {
      if (!id) forgetOpen(["terminal"]);
    });
  }, [wantsShell, currentChatId, restoreShell, shellInFront, forgetOpen]);

  // The context wheel's usage link opens the Usage and costs page in Settings.
  const handleOpenUsage = useCallback(() => openSettings("usage"), [openSettings]);

  // A link clicked anywhere in the app loads in the Browser pane; main asks for the pane to show.
  const showBrowserHere = () => updateDockLayout(keepWithChat(openPane(currentDockLayout, "browser"), "browser"));
  // Known as soon as a chat is drawn: later, a request in between would open the pane in the chat from before.
  const openBrowserRef = useRef(showBrowserHere);
  useLayoutEffect(() => {
    openBrowserRef.current = showBrowserHere;
  });
  useEffect(() => window.draggy?.browserPane?.onOpen(() => openBrowserRef.current()), []);

  useEffect(() => {
    const handleShortcuts = (e: KeyboardEvent) => {
      if (!modHeld(e) || !e.shiftKey || e.altKey) return;
      const key = e.key.toLowerCase();
      const togglePane = (pane: PaneId, open: () => void) => {
        e.preventDefault();
        // A held key repeats, and each repeat would flip the dock.
        if (e.repeat) return;
        if (dockOpen && currentDockLayout.active === pane) hideDock();
        else open();
      };
      if (key === "f") {
        togglePane("files", handleOpenFiles);
      } else if (key === "d") {
        togglePane("diff", handleOpenDiff);
      } else if (key === "b") {
        togglePane("browser", handleOpenBrowser);
      } else if (key === "l" && mode === "code" && viewMode === "chat") {
        togglePane("plan", () => pickPane("plan"));
      } else if (key === "x") {
        e.preventDefault();
        handleSwitchMode(mode === "chat" ? "code" : "chat");
      } else if (key === " ") {
        e.preventDefault();
        if (mode !== "chat") enterMode("chat");
        setViewMode("talk");
      }
    };
    window.addEventListener("keydown", handleShortcuts);
    return () => window.removeEventListener("keydown", handleShortcuts);
  }, [handleOpenFiles, handleOpenDiff, handleOpenBrowser, handleSwitchMode, enterMode, mode, viewMode, pickPane, currentDockLayout, dockOpen, hideDock]);

  // Ctrl+Shift+T opens a new terminal; the backtick needs AltGr on AZERTY.
  useEffect(() => {
    const handleTerminal = (e: KeyboardEvent) => {
      if (!modHeld(e) || e.altKey || !e.shiftKey || e.key.toLowerCase() !== "t" || !active.rootPath) return;
      e.preventDefault();
      void handleOpenTerminal();
    };
    window.addEventListener("keydown", handleTerminal);
    return () => window.removeEventListener("keydown", handleTerminal);
  }, [active.rootPath, handleOpenTerminal]);

  // Task events reach the chip and the Tasks tab from the first command on.
  useEffect(() => watchTasks(), []);

  const openInitFile = () => {
    if (!initNotice) return;
    setInitNotice(null);
    // The file pane only shows files of the open project.
    if (initNotice.project.id !== active.id) return void openOutside(initNotice.path, initNotice.project.id);
    setViewMode("chat");
    handleOpenFile(initNotice.path);
  };

  // Ctrl+Alt+B sends the command the agent is running to the background.
  useEffect(() => {
    const handleBackground = (e: KeyboardEvent) => {
      if (!modHeld(e) || !e.altKey || e.shiftKey || pressedKey(e) !== "b") return;
      const runId = latestForeground();
      if (!runId) return;
      e.preventDefault();
      void window.draggy?.commands?.detach(runId);
    };
    window.addEventListener("keydown", handleBackground);
    return () => window.removeEventListener("keydown", handleBackground);
  }, []);

  const [paletteQuery, setPaletteQuery] = useState("");
  const paletteHits = useChatRecall(paletteQuery);
  /** The name of the project a chat is in, of either side. */
  const projectNameOf = useCallback(
    (session: ChatSession | undefined) => {
      const project = session && [...projects, ...chatProjects].find((one) => one.id === workspaceIdOf(session));
      return project && workspaceLabel(project, t);
    },
    [projects, chatProjects, t],
  );
  const paletteRecall = useMemo<PaletteItem[]>(
    () =>
      paletteHits
        ? recallResults(paletteHits, new Set(store.sessions.map((s) => s.id))).map((hit) => ({
            id: `session-${hit.chatId}`,
            label: hit.title || t("newDiscussion"),
            hint: hit.excerpt.replace(/\s+/g, " "),
            meta: projectNameOf(store.sessions.find((session) => session.id === hit.chatId)),
            category: t("paletteSectionMessages"),
            icon: "chat-circle" as const,
            onSelect: () => {
              setPaletteOpen(false);
              openChat(hit.chatId);
            },
          }))
        : [],
    [paletteHits, store.sessions, projectNameOf, t, openChat],
  );

  const chatEntry = useCallback(
    (session: ChatSession, category: string): PaletteItem => ({
      id: `session-${session.id}`,
      label: session.title || t("newDiscussion"),
      meta: projectNameOf(session),
      category,
      icon: "chat-circle",
      onSelect: () => {
        setPaletteOpen(false);
        openChat(session.id);
      },
    }),
    [projectNameOf, t, openChat],
  );

  const chatOnScreen = viewMode === "chat" && !codeHome ? currentChatId : null;
  /** A temporary chat is found nowhere but on screen. */
  const keptSessions = useMemo(() => store.sessions.filter((session) => !session.temporary), [store.sessions]);

  const paletteItems = useMemo<PaletteItem[]>(() => {
    const items: PaletteItem[] = [
      {
        id: "action-new",
        label: mode === "code" && codeHome ? t("newProject") : mode === "code" ? t("newSession") : t("newDiscussion"),
        category: t("paletteSectionActions"),
        icon: "plus",
        shortcut: keyLabel("Mod+N"),
        onSelect: startNew,
      },
      ...(mode === "code" && codeHome
        ? []
        : [
            {
              id: "action-new-project",
              label: t("newProject"),
              category: t("paletteSectionActions"),
              icon: "folder-simple-plus" as const,
              onSelect: () => {
                setPaletteOpen(false);
                if (mode === "code") handleNewProject();
                else setNamingProject(true);
              },
            },
          ]),
      {
        id: "action-toggle-sidebar",
        label: t("toggleSidebar"),
        category: t("paletteSectionActions"),
        icon: "sidebar-simple",
        shortcut: keyLabel("Mod+B"),
        onSelect: () => {
          setPaletteOpen(false);
          toggleSidebar();
        },
      },
      ...(dockUsable
        ? [
            {
              id: "action-toggle-right-sidebar",
              label: t("toggleRightSidebar"),
              category: t("paletteSectionActions"),
              icon: "sidebar-simple" as const,
              shortcut: keyLabel("Mod+J"),
              onSelect: () => {
                setPaletteOpen(false);
                toggleDock();
              },
            },
          ]
        : []),
      {
        id: "action-switch-mode",
        label: mode === "chat" ? t("codeMode") : t("chatMode"),
        category: t("paletteSectionActions"),
        icon: mode === "chat" ? "code" : "chat-circle",
        shortcut: keyLabel("Mod+Shift+X"),
        onSelect: () => {
          setPaletteOpen(false);
          handleSwitchMode(mode === "chat" ? "code" : "chat");
        },
      },
      ...(imageEngine.ready && mode === "chat"
        ? [
            {
              id: "action-image",
              label: t("generateImageCommand"),
              category: t("paletteSectionActions"),
              icon: "image" as const,
              onSelect: () => {
                setPaletteOpen(false);
                setViewMode("chat");
                // The composer may not be on screen yet when leaving another page.
                setTimeout(() => fillComposer("/image "), 0);
              },
            },
          ]
        : []),
      {
        id: "action-reload",
        label: t("reloadWindow"),
        category: t("paletteSectionActions"),
        icon: "arrow-clockwise",
        shortcut: keyLabel("Mod+R"),
        onSelect: () => {
          setPaletteOpen(false);
          askToReload();
        },
      },
      {
        id: "action-shortcuts",
        label: t("keyboardShortcuts"),
        category: t("paletteSectionActions"),
        icon: "keyboard",
        shortcut: keyLabel("Mod+/"),
        onSelect: () => {
          setPaletteOpen(false);
          setShortcutsOpen(true);
        },
      },
      {
        id: "pane-files",
        label: t("projectFiles"),
        category: t("paletteSectionPanes"),
        icon: "folder-simple",
        shortcut: keyLabel("Mod+Shift+F"),
        onSelect: () => {
          setPaletteOpen(false);
          handleOpenFiles();
        },
      },
      {
        id: "pane-diff",
        label: t("diffPane"),
        category: t("paletteSectionPanes"),
        icon: "git-diff",
        shortcut: keyLabel("Mod+Shift+D"),
        onSelect: () => {
          setPaletteOpen(false);
          handleOpenDiff();
        },
      },
      {
        id: "pane-browser",
        label: t("browser"),
        category: t("paletteSectionPanes"),
        icon: "globe-simple",
        shortcut: keyLabel("Mod+Shift+B"),
        onSelect: () => {
          setPaletteOpen(false);
          handleOpenBrowser();
        },
      },
      ...(active.rootPath
        ? [
            {
              id: "pane-terminal",
              label: t("terminal"),
              category: t("paletteSectionPanes"),
              icon: "terminal-window" as const,
              shortcut: keyLabel("Mod+Shift+T"),
              onSelect: () => {
                setPaletteOpen(false);
                void handleOpenTerminal();
              },
            },
          ]
        : []),
      ...(isDockOpen(currentDockLayout)
        ? [
            {
              id: "pane-close",
              label: t("closePane"),
              category: t("paletteSectionPanes"),
              icon: "x" as const,
              shortcut: keyLabel("Mod+\\"),
              onSelect: () => {
                setPaletteOpen(false);
                if (currentDockLayout.active) updateDockLayout(closePane(currentDockLayout, currentDockLayout.active));
              },
            },
          ]
        : []),
      {
        id: "pane-plan",
        label: t("plan"),
        category: t("paletteSectionPanes"),
        icon: "check",
        shortcut: keyLabel("Mod+Shift+L"),
        onSelect: () => {
          setPaletteOpen(false);
          pickPane("plan");
        },
      },
    ];

    for (const group of SETTINGS_GROUPS) {
      for (const page of group.pages) {
        items.push({
          id: `settings-${page.id}`,
          label: t(page.label),
          category: t("paletteSectionSettings"),
          icon: page.icon,
          words: wordsFor(OLD_PLACES, page.label, settings.language).join(" "),
          onSelect: () => {
            setPaletteOpen(false);
            openSettings(page.id);
          },
        });
      }
    }
    items.push({
      id: "settings-updates",
      label: t("settingsUpdates"),
      category: t("paletteSectionSettings"),
      icon: "arrow-clockwise",
      onSelect: () => {
        setPaletteOpen(false);
        openUpdates();
      },
    });

    for (const s of sortSessions(keptSessions, "activity")) items.push(chatEntry(s, t("paletteSectionSessions")));

    for (const p of mode === "chat" ? [...chatProjects, ...projects] : [...projects, ...chatProjects]) {
      items.push({
        id: `project-${p.id}`,
        label: workspaceLabel(p, t),
        category: t("paletteSectionProjects"),
        icon: "folder-simple",
        onSelect: () => {
          setPaletteOpen(false);
          handleSelectWorkspace(p.id);
        },
      });
    }

    for (const m of paletteModels) {
      items.push({
        id: `model-${m.name}`,
        label: m.name,
        category: t("paletteSectionModels"),
        icon: "logo",
        onSelect: () => {
          setPaletteOpen(false);
          selectModelHere(m.name);
        },
      });
    }

    return items;
  }, [
    mode,
    settings.language,
    codeHome,
    t,
    handleNewProject,
    startNew,
    toggleSidebar,
    dockUsable,
    toggleDock,
    handleSwitchMode,
    handleOpenFiles,
    handleOpenDiff,
    handleOpenBrowser,
    handleOpenTerminal,
    pickPane,
    active.rootPath,
    updateDockLayout,
    currentDockLayout,
    openSettings,
    openUpdates,
    keptSessions,
    chatEntry,
    projects,
    chatProjects,
    handleSelectWorkspace,
    paletteModels,
    selectModelHere,
    imageEngine.ready,
  ]);

  return (
    <ProjectRulesContext.Provider value={projectRules}>
    <AnswerQuestionContext.Provider value={runs.answerQuestion}>
    <OpenOutsideContext.Provider value={openOutside}>
    <MediaProvider workspaceId={active.rootPath ? active.id : `chat:${currentChatId}`} notify={sayMediaProblem}>
    <TranscriptViewRevisionContext.Provider value={viewRevision}>
    <div className="app-shell w-screen h-screen overflow-hidden flex flex-col transition-colors duration-300 bg-surface-canvas text-text-primary">
      <TitleBar
        t={t}
        onOpenUpdate={updateOffer ? openUpdates : undefined}
        sidebarOpen={sidebarOpen}
        onToggleSidebar={toggleSidebar}
        dockOpen={dockOpen}
        onToggleDock={dockUsable ? toggleDock : undefined}
        sidebarCovered={settingsOpen}
        title={viewMode === "chat" ? currentSession?.title : undefined}
        diffStats={
          codePanes && gitStatus
            ? {
                added: (gitStatus.counts?.added ?? 0) + (gitStatus.counts?.untracked ?? 0),
                modified: (gitStatus.counts?.modified ?? 0) + (gitStatus.counts?.renamed ?? 0),
                removed: gitStatus.counts?.deleted ?? 0,
              }
            : null
        }
        onOpenDiff={codePanes ? () => handleOpenDiff() : undefined}
        onOpenPlan={codePanes ? () => pickPane("plan") : undefined}
        planProgress={
          codePanes && currentChatId && runs.running.includes(currentChatId) && currentSession?.plan?.length
            ? planProgress(currentSession.plan, t)
            : null
        }
      />
      <CrashNotice t={t} onExport={() => openSettings("diagnostics")} />
      <KeyringNotice t={t} />

      <div className="flex-1 w-full flex min-h-0 overflow-hidden relative">
        {compare !== undefined && (
          <CompareView
            entries={compare}
            getSession={store.getSession}
            label={modelLabel}
            t={t}
            busy={Boolean(chatId && store.getSession(chatId)?.isGenerating)}
            onStart={onStartCompare}
            onStop={runs.stop}
            onContinue={onContinueCompare}
            onClose={() => setCompare(undefined)}
          />
        )}

        {rewind && (
          <RewindDialog
            request={rewind}
            t={t}
            busy={() => Boolean(store.getSession(rewind.chatId)?.isGenerating)}
            onClose={() => setRewind(null)}
            onRewound={async (cutAt) => {
              const cut = await (rewind.edit === undefined ? runs.rewindTo(rewind.chatId, cutAt) : runs.editMessage(rewind.chatId, cutAt, rewind.edit));
              if (cut) setRewind(null);
              return cut;
            }}
          />
        )}

        {removingProjectId && (
          <ConfirmDialog
            title={t("removeProject")}
            body={t("confirmRemoveProject").replace(
              "{name}",
              workspaceLabel(
                workspaces.workspaces.find(
                  (one) => one.id === removingProjectId,
                ),
                t,
              ),
            )}
            confirmLabel={t("removeProject")}
            cancelLabel={t("cancel")}
            onCancel={() => setRemovingProjectId(null)}
            onConfirm={() => {
              const id = removingProjectId;
              setRemovingProjectId(null);
              void removeProject(id);
            }}
          />
        )}

        <Toast
          open={Boolean(finishedChatId)}
          onClose={() => setFinishedChatId(null)}
          icon={<Icon name="check" size={16} className="text-text-secondary" />}
          title={t("taskFinished")}
          description={store.sessions.find((one) => one.id === finishedChatId)?.title}
          action={{
            label: t("openSession"),
            onClick: () => {
              if (finishedChatId) openChat(finishedChatId);
              setFinishedChatId(null);
            },
          }}
        />

        {/* It waits for the finished and view notices, which take the same place. */}
        <Toast
          open={Boolean(initNotice) && !finishedChatId && !viewToast}
          onClose={closeInitNotice}
          duration={8000}
          title={initNotice ? t(initNotice.created ? "initWritten" : "initExists").replace("{name}", initNotice.name) : undefined}
          description={<span className="wrap-anywhere">{initNotice?.project.rootPath}</span>}
          action={{ label: t("openFile"), onClick: openInitFile }}
        />

        <Toast
          open={Boolean(store.storageWarning)}
          onClose={() => store.setStorageWarning(null)}
          tone="danger"
          title={store.storageWarning ?? undefined}
        />

        <Toast
          open={Boolean(store.chatStorageProblem)}
          onClose={store.dismissChatStorageProblem}
          tone="danger"
          title={store.chatStorageProblem ? storageProblemText(store.chatStorageProblem, t) : undefined}
        />

        {/* It waits for the other two, which take the same place and often have the same cause. */}
        <Toast
          open={Boolean(settingsProblem) && !store.chatStorageProblem && !store.storageWarning}
          onClose={onDismissSettingsProblem}
          tone="danger"
          title={settingsProblem ? t("settingsNotSaved").replace("{reason}", () => backendError(settingsProblem)) : undefined}
        />

        <Toast
          open={Boolean(workspaces.problem) && !settingsProblem && !store.chatStorageProblem && !store.storageWarning}
          onClose={workspaces.dismissProblem}
          tone="danger"
          title={workspaces.problem ? projectsProblemText(workspaces.problem, t) : undefined}
        />

        {typeof viewToast === "string" && <Toast key={viewToast} open onClose={closeViewToast} duration={1500} title={viewToast} />}
        {viewToast && typeof viewToast !== "string" && (
          <Toast
            key={viewToast.id}
            open
            onClose={closeViewToast}
            duration={8000}
            title={clearedCount === 1 ? t("queueClearedOne") : t("queueCleared").replace("{count}", String(clearedCount))}
            action={{
              label: t("undoChange"),
              onClick: () => {
                const { chatId, cleared, notes } = viewToast;
                // With the reply over, notes wait in the queue like any it left unread.
                const replying = runs.running.includes(chatId);
                if (replying) notes.forEach((note) => runs.steer(chatId, note));
                runs.restoreQueued(chatId, replying ? cleared : [...notes.map((content) => ({ id: generateId(), content })), ...cleared]);
                closeViewToast();
              },
            }}
          />
        )}

        <ErrorBoundary scope="area" className={sidebarOpen ? "w-64 flex-shrink-0 border-e border-rule" : "hidden"}>
        <Sidebar
          covered={settingsOpen}
          mode={mode}
          codeHome={codeHome}
          activeWorkspaceId={active.id}
          projects={projects}
          chatProjects={chatProjects}
          onNewChatProject={handleNewChatProject}
          onMoveChat={moveChat}
          onDeleteChatProject={(id, withChats) => void deleteChatProject(id, withChats)}
          onRenameProject={(id, name) => void workspaces.rename(id, name)}
          runningSessionIds={runningHere}
          sessions={sidebarSessions}
          loading={!store.hydrated}
          currentChatId={currentChatId}
          t={t}
          onSwitchMode={handleSwitchMode}
          onNewChat={handleNewChat}
          onNewProject={handleNewProject}
          onSelectChat={openChat}
          onDeleteChat={handleDeleteChat}
          onRenameChat={(id, newTitle) => {
            store.updateSession(id, (s) => ({ ...s, title: newTitle }));
          }}
          transcriptView={settings.transcriptView}
          onChangeChatView={setTranscriptView}
          onPinChat={(id) => {
            store.updateSession(id, (s) => ({ ...s, pinned: !s.pinned }));
          }}
          onExportChat={function exportChat(id, format, choices) {
            const session = store.getSession(id);
            if (!session) return;
            // The session archive is made by Rust, which reads the messages itself.
            if (session.unloaded && format !== "session") {
              void store.loadChat(id).then((loaded) => loaded && exportChat(id, format, choices));
              return;
            }
            if (format === "recipe") {
              const recipe = recipeFromChat(session, permissionMode);
              if (!recipe) {
                setViewToast(t("recipeExportEmpty"));
                return;
              }
              window.draggy?.recipes
                ?.export({ recipe })
                .then((result) => {
                  if (result.success && result.saved) setViewToast(t("recipeExported"));
                  else if (!result.success) store.setStorageWarning(backendError(result.error) || t("recipeExportFailed"));
                })
                .catch((error: unknown) => {
                  logSwallow("chat", error, "the recipe was not saved");
                  store.setStorageWarning(t("recipeExportFailed"));
                });
              return;
            }
            if (format === "session") {
              window.draggy
                ?.exportSession({ chatId: id, defaultName: session.title })
                ?.catch(exportFailed);
              return;
            }
            const now = new Date();
            const content = transcriptText(session, format === "md" ? "md" : "html", { now, ...choices });
            window.draggy
              ?.exportChat({ defaultName: transcriptFilename(session, format, now), content, ext: format })
              ?.catch(exportFailed);
          }}
          onCopyChat={(id, format, choices) => {
            const session = store.sessions.find((s) => s.id === id);
            if (!session) return;
            // The same text Export saves: the Markdown or HTML transcript, or the session archive's chat.json.
            const sessionJson = format === "session" ? window.draggy?.sessionJson({ chatId: id }) : undefined;
            const transcript = async (as: "md" | "html") => {
              const loaded = await store.loadChat(id);
              if (!loaded) throw new Error(t("exportCopyFailed"));
              return transcriptText(loaded, as, choices);
            };
            const pending = format === "session" ? sessionJson : session.unloaded ? transcript(format) : undefined;
            const copied = pending ? copyPendingText(pending) : format === "session" ? Promise.resolve(false) : copyText(transcriptText(session, format, choices));
            void copied.then((done) => setViewToast(done ? t("exportCopied") : t("exportCopyFailed")));
          }}
          onImportSession={() => {
            window.draggy
              ?.importSession({ workspaceId: active.id })
              ?.then((result) => {
                if (result.imported && result.chat) {
                  store.addSession(settleSession(result.chat));
                  selectChat(result.chat.id);
                } else if (result.reason) store.setStorageWarning(t(IMPORT_REFUSAL[result.reason]));
              })
              .catch((error: unknown) => {
                logSwallow("chat", error, "the session archive was not imported");
                store.setStorageWarning(backendError(error));
              });
          }}
          onViewTalk={() => {
            leaveChatProject();
            setSelectedChatId(generateId());
            setViewMode("talk");
          }}
          onOpenSettings={openSettings}
          onSelectWorkspace={handleSelectWorkspace}
          onRemoveWorkspace={handleRemoveWorkspace}
          onNewTask={(id) => void handleNewTask(id)}
          open={sidebarOpen}
          onToggleOpen={toggleSidebar}
          onOpenPalette={() => {
            setPaletteCommands(false);
            setPaletteOpen(true);
          }}
        />
        </ErrorBoundary>

        <ErrorBoundary scope="area" resetKey={`${viewMode} ${currentChatId}`} className="flex-1 min-w-0">
        <MainColumn
          covered={chatCovered}
          dockAbove={dockAbove}
          arrivingModel={arrivingModel}
          engineInstall={engineInstall}
          settings={settings}
          t={t}
          viewMode={viewMode}
          mode={mode}
          codeHome={codeHome}
          projects={projects}
          active={active}
          canvasPath={canvasPath}
          projectPage={
            mode === "chat" && inChatProject
              ? {
                  project: active,
                  chats: sortSessions(visibleSessions, "activity"),
                  onOpenChat: openChat,
                  onInstructions: (text) => workspaces.setInstructions(active.id, text),
                  model: turnModel ?? "",
                  fixedContext: effectiveSettings.fixedContextSize,
                  embedModel: settings.embedModel,
                  libraryOn: settings.libraryEnabled,
                  onFilesIndexed: refreshLibraryReadiness,
                }
              : undefined
          }
          currentChatId={currentChatId}
          currentSession={currentSession}
          preview={preview}
          openedAt={openedAt}
          turnModel={turnModel}
          skills={skills}
          effectiveSettings={effectiveSettings}
          gitStatus={gitStatus}
          seedPrompt={seedPrompt}
          observeWorkArea={observeWorkArea}
          onSetTreeOpen={setTreeOpen}
          onSelectWorkspace={handleSelectWorkspace}
          onNewProject={handleNewProject}
          onOpenProjectMemory={openMemorySettings}
          onSelectFile={handleOpenFile}
          agentErrors={agentErrors}
          chatNotice={chatNotice}
          siteQuestions={
            <BrowserConsentCards
              questions={siteQuestions.questions}
              chatId={currentChatId}
              titleOf={(id) => store.sessions.find((one) => one.id === id)?.title}
              onSettled={siteQuestions.settle}
              t={t}
            />
          }
          onSendMessage={(content, attachments, typedText) => {
            const chatId = currentChatId!;
            withAgent(typedText, (agent) =>
              sendTyped(chatId, typedText ?? content, attachments, () => runs.send(chatId, content, attachments, typedText, agent)),
            );
          }}
          onRegenerateChat={onRegenerateChat}
          onSwitchVersionChat={onSwitchVersionChat}
          onForkChat={onForkChat}
          onRewindChat={onRewindChat}
          onEditMessageChat={onEditMessageChat}
          onToggleTemporary={mode === "chat" ? toggleTemporaryChat : undefined}
          onStopGeneration={() => runs.stop(currentChatId!)}
          onContinueGeneration={() => runs.continueGeneration(currentChatId!)}
          onApproval={runs.answerApproval}
          onRevert={handleRevert}
          onInitProject={initProject}
          onCompact={() => whileUnfinished("reply", runs.compact(currentChatId!))}
          composerQueue={composerQueue}
          onOpenUsage={handleOpenUsage}
          onMeasureContext={measureContext}
          onSelectModel={selectModelHere}
          onPickPersona={pickPersona}
          onCompare={() => setCompare(null)}
          onOpenSettings={openSettings}
          onNewChat={handleNewChat}
          onTalkTurn={handleTalkTurn}
          onUpdateSettings={updateSettings}
          onLeaveTalk={() => setViewMode("chat")}
          onSeedUsed={onSeedUsed}
          patchFromComposer={patchFromComposer}
          noLimits={noLimits.noLimits}
          preset={preset}
          onPreset={selectPreset}
          // Until the engine has answered, nothing is known to be missing.
          imageReady={imageEngine.ready || !imageEngine.success}
          onNoLimits={viewMode === "chat" ? noLimits.toggle : undefined}
          onPermissionMode={
            mode === "code"
              ? (next, planReturn) => workspaces.setPermissionMode(active.id, next, planReturn)
              : undefined
          }
          onOpenDiff={handleOpenDiff}
          dockNode={
            <ErrorBoundary
              scope="area"
              resetKey={currentDockLayout.active}
              onClose={currentDockLayout.active ? () => updateDockLayout(closePane(currentDockLayout, currentDockLayout.active!)) : undefined}
              className="flex-shrink-0 border-s border-rule"
              style={{ width: currentDockLayout.width }}
            >
            <Dock
              layout={currentDockLayout}
              onLayoutChange={updateDockLayout}
              onShellsGone={saveDockLayout}
              onNewPane={openStartPage}
              start={{
                onOpenFiles: () => void handleOpenFiles(),
                onOpenDiff: codePanes ? () => handleOpenDiff() : undefined,
                onOpenBrowser: handleOpenBrowser,
                onOpenTerminal: active.rootPath ? () => void handleOpenTerminal() : undefined,
                onOpenPlan: codePanes ? () => pickPane("plan") : undefined,
                hasPlan,
              }}
              canvasPath={canvasPath}
              hasPlan={hasPlan}
              chatId={currentChatId ?? null}
              planItems={currentSession?.plan}
              isRunning={runs.running.includes(currentChatId!)}
              width={currentDockLayout.width}
              workspaceId={dockWorkspaceId}
              rootPath={dockRootPath}
              gitStatus={gitStatus}
              otherChatTitle={(id) => {
                const chat = id === currentChatId ? undefined : store.sessions.find((one) => one.id === id);
                return chat && (chat.title || t("newDiscussion"));
              }}
              t={t}
              resize={paneResize}
              onPlanChange={(items: PlanItem[]) =>
                store.updateSession(currentChatId!, (session) => ({
                  ...session,
                  plan: items,
                }))
              }
              onContinuePlan={() =>
                runs.send(currentChatId!, t("continuePlan"))
              }
              awaitingPlanReview={mode === "code" && permissionMode === "plan"}
              onProceedPlan={() => {
                if (!currentChatId) return;
                proceedChatRef.current = currentChatId;
                workspaces.setPermissionMode(active.id, "ask");
              }}
              onCloseCanvas={closeCanvas}
              onFollowCanvas={followCanvas}
              onOpenFile={(path) => setCanvas({ workspaceId: dockWorkspaceId, path })}
              onSendReviewComment={(prompt) =>
                currentChatId && runs.send(currentChatId, prompt)
              }
              isAbove={dockAbove}
              task={activeTask?.task ?? null}
              onTaskDone={() => {
                if (!activeTask) return;
                const done = active.id;
                handleSelectWorkspace(activeTask.parentId);
                void removeProject(done);
              }}
              onOpenParent={() => activeTask && handleSelectWorkspace(activeTask.parentId)}
            />
            </ErrorBoundary>
          }
        />
        </ErrorBoundary>

        <div
          ref={settingsRef}
          className={
            viewMode === "settings"
              ? "absolute inset-0 z-20 flex flex-col bg-[var(--bg-base)]"
              : "absolute inset-0 z-20 flex flex-col bg-[var(--bg-base)] invisible pointer-events-none [content-visibility:hidden]"
          }
          aria-hidden={viewMode !== "settings"}
        >
          <ErrorBoundary scope="area" onClose={closeSettings}>
          <SettingsPage
            settings={settings}
            chatModel={model}
            request={settingsRequest}
            onUpdate={updateSettings}
            onSelectChatModel={onSelectModel}
            projects={projects}
            activeProjectId={mode === "code" && !codeHome ? active.id : null}
            onAddProject={addProject}
            onRenameProject={(id, name) => void workspaces.rename(id, name)}
            onSetPermissionMode={workspaces.setPermissionMode}
            onRevokeGrant={workspaces.revokeGrant}
            onRemoveProject={(id) => void removeProject(id)}
            runWorkspaces={runWorkspaces}
            onRunRoutine={background.startRoutine}
            onOpenChat={openChat}
            onNewChat={() => {
              closeSettings();
              handleNewChat();
            }}
            sessions={store.sessions.filter((session) => !session.temporary)}
            onResearchFollowUp={followUpResearch}
            onClearChats={() => clearSide("chat")}
            onClearSessions={() => clearSide("code")}
            onLibraryChange={refreshLibraryReadiness}
            startDownloads={startDownloads}
            onTabChange={(tab) => void (settingsTab.current = tab)}
            onClose={closeSettings}
            active={viewMode === "settings"}
          />
          </ErrorBoundary>
        </div>
      </div>

      <SearchDialog
        open={paletteOpen}
        onClose={() => setPaletteOpen(false)}
        commands={paletteCommands}
        items={paletteItems}
        extraItems={paletteRecall}
        onQueryChange={setPaletteQuery}
        sessions={keptSessions}
        chatOnScreen={chatOnScreen}
        chatEntry={chatEntry}
        language={settings.language}
        t={t}
      />

      {namingProject && <ProjectNameDialog project={null} onClose={() => setNamingProject(false)} onSave={(name) => void handleNewChatProject(name)} t={t} />}

      {noLimits.dialog}

      <ShortcutsSheet
        open={shortcutsOpen}
        onClose={() => setShortcutsOpen(false)}
        t={t}
      />
    </div>
    </TranscriptViewRevisionContext.Provider>
    </MediaProvider>
    </OpenOutsideContext.Provider>
    </AnswerQuestionContext.Provider>
    </ProjectRulesContext.Provider>
  );
}

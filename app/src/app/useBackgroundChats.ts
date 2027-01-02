import { swallowed } from "../logger";
import { useCallback, useEffect, useRef } from "react";
import type { AppSettings, Workspace } from "../types";
import type { ToolEnvironment } from "../tools/registry";
import type { AgentRuns } from "./useAgentRuns";
import type { SessionStore } from "./useSessions";
import { isProject } from "./modes";
import { narrowPermission } from "../chat/agentPolicy";
import { rulesFor } from "../agent/permissionRules";
import { generateId } from "../utils";
import { dueRoutines, dueSlot, msToNextMinute, runTitle } from "../routines/scheduler";
import type { Routine, RoutineRun } from "../routines/store";
import { addRun, dropExcerpts, onChatsDeleted, runResult } from "../routines/history";

interface Input {
  store: SessionStore;
  runs: AgentRuns;
  workspaces: Workspace[];
  environment: ToolEnvironment;
  /** The workspaces with documents to search. */
  indexedWorkspaces: string[];
  settings: AppSettings;
  updateSettings: (patch: Partial<AppSettings>) => void;
  /** False until the chats and projects have loaded, so no run starts on half a picture. */
  ready: boolean;
  t: (key: string) => string;
}

/** The tools a chat in `workspace` gets, whichever workspace is on screen. */
export function environmentFor(base: ToolEnvironment, workspace: Workspace, code: boolean, libraryReady: boolean, hasGit = false): ToolEnvironment {
  const hasCommands = Boolean(window.draggy?.commands);
  return {
    ...base,
    canRunCommands: code && hasCommands,
    canElevate: false,
    libraryReady,
    chatFolder: !code && !workspace.rootPath && hasCommands,
    hasFolder: Boolean(workspace.rootPath),
    projectRoot: workspace.rootPath ?? undefined,
    hasGit,
  };
}

/** Scheduled routines: chats nobody is looking at. Each runs in its own project with its own permission
 * mode, whatever is on screen. */
export function useBackgroundChats(input: Input) {
  const latest = useRef(input);
  const routinesRef = useRef<Routine[]>(input.settings.routines);
  // Read by timers and listeners, which must see the newest props without being set up again.
  useEffect(() => {
    latest.current = input;
    routinesRef.current = input.settings.routines;
  });
  const running = useRef(new Set<string>());

  const patchRoutine = useCallback((id: string, patch: Partial<Routine>) => {
    const next = routinesRef.current.map((routine) => (routine.id === id ? { ...routine, ...patch } : routine));
    routinesRef.current = next;
    latest.current.updateSettings({ routines: next });
  }, []);

  useEffect(
    () =>
      onChatsDeleted((chatIds) => {
        const next = dropExcerpts(routinesRef.current, chatIds);
        if (!next) return;
        routinesRef.current = next;
        latest.current.updateSettings({ routines: next });
      }),
    [],
  );

  const finishRun = useCallback(
    (id: string, chatId: string, status: "done" | "failed") => {
      const history = routinesRef.current.find((one) => one.id === id)?.history;
      const result = runResult(latest.current.store.getSession(chatId)?.messages ?? []);
      patchRoutine(id, { lastStatus: status, history: history?.map((run): RoutineRun => (run.chatId === chatId ? { ...run, ...result, status } : run)) });
    },
    [patchRoutine],
  );

  const startRoutine = useCallback(
    /** `slot` is the scheduled time this run answers; absent for a run the user asked for. */
    async (id: string, slot?: number) => {
      const { store, runs, workspaces, environment, indexedWorkspaces, settings, t } = latest.current;
      const routine = routinesRef.current.find((one) => one.id === id);
      if (!routine || running.current.has(id)) return;
      const workspace = workspaces.find((one) => one.id === routine.workspaceId);
      const now = Date.now();
      // A run by hand leaves the missed slots waiting.
      const counted = routine.catchUp === "all" ? { caughtUpTo: slot ?? routine.caughtUpTo ?? routine.lastRunAt ?? routine.createdAt } : {};
      if (!workspace || !routine.prompt.trim()) {
        const history = addRun(routine.history, { chatId: null, startedAt: now, status: "failed" });
        patchRoutine(id, { ...counted, lastRunAt: now, lastStatus: "failed", history });
        return;
      }
      const chatId = generateId();
      store.addSession({
        id: chatId,
        workspaceId: workspace.id,
        title: runTitle(routine.name, new Date(now)),
        messages: [],
        updatedAt: now,
        isGenerating: false,
      });
      running.current.add(id);
      const history = addRun(routine.history, { chatId, startedAt: now, status: "running" });
      patchRoutine(id, { ...counted, lastStatus: "running", lastChatId: chatId, lastRunAt: now, history });
      const git = workspace.rootPath
        ? await window.draggy?.git?.status(workspace.id).catch(swallowed("app", "without an answer the routine runs without the git tools"))
        : undefined;
      runs.setChatContext(chatId, {
        workspaceId: workspace.id,
        environment: environmentFor(environment, workspace, isProject(workspace), settings.libraryEnabled && indexedWorkspaces.includes(workspace.id), Boolean(git?.available && git.isRepo)),
        // The most a routine may do is the mode saved on it. Nobody answers a prompt, so a call that
        // needs approval is refused.
        // A chat has no project folder, so its routines are capped at turbo.
        permission: { mode: isProject(workspace) ? routine.permissionMode : narrowPermission("turbo", routine.permissionMode), grants: [], rules: rulesFor(settings.permissionRules, workspace, workspaces) },
        unattended: true,
        endsWithTurn: true,
        onEnded: (endedChat, outcome) => {
          // A cut reply goes on in a bigger window, still under this routine's permission.
          if (outcome.continuing) return;
          running.current.delete(id);
          runs.setChatContext(endedChat, null);
          const failed = outcome.failed || outcome.aborted;
          finishRun(id, endedChat, failed ? "failed" : "done");
          void window.draggy?.notifyShow(routine.name, t(failed ? "routineRunFailed" : "routineRunDone"))?.catch(swallowed("app", "a notification that did not show changes nothing"));
        },
      });
      runs.send(chatId, routine.prompt);
    },
    [patchRoutine, finishRun],
  );

  // One timer, on the minute. The first tick also catches up what was missed, as each routine asks.
  useEffect(() => {
    if (!input.ready) return;
    let timer: ReturnType<typeof setTimeout>;
    const tick = () => {
      const now = Date.now();
      for (const routine of dueRoutines(routinesRef.current, now, running.current)) void startRoutine(routine.id, dueSlot(routine, now) ?? undefined);
      timer = setTimeout(tick, msToNextMinute(Date.now()));
    };
    tick();
    return () => clearTimeout(timer);
  }, [input.ready, startRoutine]);

  return { startRoutine };
}

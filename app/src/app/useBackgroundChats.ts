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
import { dueRoutines, msToNextMinute, runTitle } from "../routines/scheduler";
import type { Routine } from "../routines/store";

interface Input {
  store: SessionStore;
  runs: AgentRuns;
  workspaces: Workspace[];
  environment: ToolEnvironment;
  settings: AppSettings;
  updateSettings: (patch: Partial<AppSettings>) => void;
  /** False until the chats and projects have loaded, so no run starts on half a picture. */
  ready: boolean;
  t: (key: string) => string;
}

/** The tools a chat in `workspace` gets, whichever workspace is on screen. */
function environmentFor(base: ToolEnvironment, workspace: Workspace, code: boolean): ToolEnvironment {
  const hasCommands = Boolean(window.draggy?.commands);
  return {
    ...base,
    canRunCommands: code && hasCommands,
    canElevate: false,
    libraryReady: base.libraryReady && !code,
    chatFolder: !code && !workspace.rootPath && hasCommands,
    hasFolder: Boolean(workspace.rootPath),
    projectRoot: workspace.rootPath ?? undefined,
    hasGit: false,
  };
}

/** Chats nobody is looking at: scheduled routines. Each runs in its own project with its own permission mode, whatever is on screen. */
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

  const startRoutine = useCallback(
    (id: string) => {
      const { store, runs, workspaces, environment, settings, t } = latest.current;
      const routine = routinesRef.current.find((one) => one.id === id);
      if (!routine || running.current.has(id)) return;
      const workspace = workspaces.find((one) => one.id === routine.workspaceId);
      const now = Date.now();
      if (!workspace || !routine.prompt.trim()) {
        patchRoutine(id, { lastRunAt: now, lastStatus: "failed" });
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
      patchRoutine(id, { lastRunAt: now, lastStatus: "running", lastChatId: chatId });
      runs.setChatContext(chatId, {
        workspaceId: workspace.id,
        environment: environmentFor(environment, workspace, isProject(workspace)),
        // The most the routine may do is the mode saved on it. Nobody answers a prompt, so a call that
        // needs approval is refused.
        // A chat has no project folder, so its routines are capped at turbo.
        permission: { mode: isProject(workspace) ? routine.permissionMode : narrowPermission("turbo", routine.permissionMode), grants: [], rules: rulesFor(settings.permissionRules, workspace) },
        unattended: true,
        endsWithTurn: true,
        onEnded: (endedChat, outcome) => {
          running.current.delete(id);
          runs.setChatContext(endedChat, null);
          const failed = outcome.failed || outcome.aborted;
          patchRoutine(id, { lastStatus: failed ? "failed" : "done" });
          void window.draggy?.notifyShow(routine.name, t(failed ? "routineRunFailed" : "routineRunDone"))?.catch(swallowed("app", "a notification that did not show changes nothing"));
        },
      });
      runs.send(chatId, routine.prompt);
    },
    [patchRoutine],
  );

  // One timer, on the minute. The first tick also catches up one run missed while the computer slept.
  useEffect(() => {
    if (!input.ready) return;
    let timer: ReturnType<typeof setTimeout>;
    const tick = () => {
      for (const routine of dueRoutines(routinesRef.current, Date.now(), running.current)) startRoutine(routine.id);
      timer = setTimeout(tick, msToNextMinute(Date.now()));
    };
    tick();
    return () => clearTimeout(timer);
  }, [input.ready, startRoutine]);

  return { startRoutine };
}

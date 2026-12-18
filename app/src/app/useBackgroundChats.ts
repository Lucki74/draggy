import { swallowed } from "../logger";
import { useCallback, useEffect, useRef } from "react";
import type { AppSettings, ChatSession, RemoteAppMessage, Workspace } from "../types";
import type { ToolEnvironment } from "../tools/registry";
import type { AgentRuns } from "./useAgentRuns";
import type { SessionStore } from "./useSessions";
import { isProject } from "./modes";
import { narrowPermission } from "../chat/agentPolicy";
import { rulesFor } from "../agent/permissionRules";
import { generateId, titleFromContent, writeLocalStorage } from "../utils";
import { dueRoutines, msToNextMinute, runTitle } from "../routines/scheduler";
import type { Routine } from "../routines/store";
import { answerFor, approvalText, deviceOf, keepPaired, readChatMap, resolveChat, type ChatMap } from "../remote/chats";

const CHAT_MAP_KEY = "draggy_remote_chats";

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

function lastReply(session: ChatSession | undefined): string {
  const messages = session?.messages ?? [];
  for (let i = messages.length - 1; i >= 0; i--) {
    if (messages[i].role === "assistant") return messages[i].content.trim();
  }
  return "";
}

/** Chats nobody is looking at: scheduled routines, and conversations from a paired phone or tablet. Each
 * runs in its own project with its own permission mode, whatever is on screen. */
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

  // Paired devices.
  const chatMap = useRef<ChatMap | null>(null);
  const loadMap = (): ChatMap => {
    chatMap.current ??= readChatMap(localStorage.getItem(CHAT_MAP_KEY));
    return chatMap.current;
  };
  const saveMap = (map: ChatMap) => {
    chatMap.current = map;
    writeLocalStorage(CHAT_MAP_KEY, JSON.stringify(map));
  };

  useEffect(() => {
    const api = window.draggy?.remote;
    if (!api || !input.ready) return;
    // Which device each open approval was sent to. Only that device may answer it.
    const asked = new Map<string, string>();

    const tell = (deviceId: string, message: RemoteAppMessage) =>
      void api.send(deviceId, message).catch(swallowed("remote", "a device that went away misses this message"));

    const offMessage = api.onMessage(({ deviceId, message }) => {
      const { store, runs, workspaces, environment, settings, t } = latest.current;
      const map = loadMap();

      if (message.t === "answer") {
        if (asked.get(message.id) !== deviceId) return;
        asked.delete(message.id);
        runs.answerApproval(message.id, answerFor(message.allow));
        return;
      }
      if (message.t === "stop") {
        const chatId = map[deviceId];
        if (chatId) runs.stop(chatId);
        tell(deviceId, { t: "notice", text: t("remoteStopped") });
        return;
      }

      const fresh = message.t === "new";
      const resolved = resolveChat(map, deviceId, generateId(), fresh);
      const chatId = resolved.chatId;
      if (resolved.created) {
        const old = map[deviceId];
        if (old) runs.stop(old);
        saveMap(resolved.map);
      }
      const workspace = workspaces.find((one) => one.id === settings.remoteWorkspaceId) ?? workspaces[0];
      if (!workspace) return;
      if (resolved.created) {
        store.addSession({
          id: chatId,
          workspaceId: workspace.id,
          title: message.text.trim() ? titleFromContent(message.text, t("remoteChatTitle")) : t("remoteChatTitle"),
          messages: [],
          updatedAt: Date.now(),
          isGenerating: false,
        });
      }
      if (fresh) {
        tell(deviceId, { t: "notice", text: t("remoteNewChat") });
        if (!message.text.trim()) return;
      }

      const code = settings.remoteMode === "code" && isProject(workspace);
      runs.setChatContext(chatId, {
        workspaceId: workspace.id,
        environment: environmentFor(environment, workspace, code),
        // Calls ask on the device like anywhere else, under the same rules; nothing is remembered from a button.
        permission: { mode: "ask", grants: [], rules: rulesFor(settings.permissionRules, workspace) },
        onApproval: (approval) => {
          const target = deviceOf(loadMap(), chatId);
          if (!target) {
            runs.answerApproval(approval.id, "no");
            return;
          }
          asked.set(approval.id, target);
          void api
            .send(target, { t: "approval", id: approval.id, text: approvalText(approval, { ask: latest.current.t("remoteAllowAsk") }) })
            .then((result) => {
              if (!result.success) runs.answerApproval(approval.id, "no");
            })
            .catch(() => runs.answerApproval(approval.id, "no"));
        },
        onEnded: () => {
          // The store settles a moment after the turn ends.
          setTimeout(() => {
            const target = deviceOf(loadMap(), chatId);
            if (!target) return;
            const text = lastReply(latest.current.store.getSession(chatId));
            tell(target, { t: "status", working: false });
            tell(target, { t: "reply", text: text || latest.current.t("remoteNoReply") });
          }, 150);
        },
      });
      tell(deviceId, { t: "status", working: true });
      if (runs.running.includes(chatId)) runs.enqueue(chatId, message.text);
      else runs.send(chatId, message.text);
    });

    // A device that was revoked loses its chats and every question it was asked.
    const offStatus = api.onStatus((status) => {
      const paired = status.devices.map((device) => device.id);
      const map = loadMap();
      const kept = keepPaired(map, paired);
      if (Object.keys(kept).length !== Object.keys(map).length) saveMap(kept);
      for (const [approvalId, deviceId] of asked) {
        if (!paired.includes(deviceId)) {
          asked.delete(approvalId);
          latest.current.runs.answerApproval(approvalId, "no");
        }
      }
    });

    return () => {
      if (typeof offMessage === "function") offMessage();
      if (typeof offStatus === "function") offStatus();
    };
  }, [input.ready]);

  return { startRoutine };
}

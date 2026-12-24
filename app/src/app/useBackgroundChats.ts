import { swallowed } from "../logger";
import { useCallback, useEffect, useRef } from "react";
import type { AppSettings, ChatSession, RemoteAppMessage, RemoteDeviceMessage, Workspace } from "../types";
import type { ToolEnvironment } from "../tools/registry";
import type { ChatContext } from "../agent/taskManager";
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
  /** The workspaces with documents to search. */
  indexedWorkspaces: string[];
  settings: AppSettings;
  updateSettings: (patch: Partial<AppSettings>) => void;
  /** False until the chats and projects have loaded, so no run starts on half a picture. */
  ready: boolean;
  t: (key: string) => string;
}

type RemotePrompt = { text: string; code: boolean; chatId: string; workspaceId: string };
type RemoteReply = { chatId: string; turn: number; text: string; started: boolean; timer?: ReturnType<typeof setTimeout> };

/** The tools a chat in `workspace` gets, whichever workspace is on screen. */
function environmentFor(base: ToolEnvironment, workspace: Workspace, code: boolean, libraryReady: boolean, hasGit = false): ToolEnvironment {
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

function lastReply(session: ChatSession | undefined): string {
  const messages = session?.messages ?? [];
  for (let i = messages.length - 1; i >= 0; i--) {
    if (messages[i].role === "assistant") {
      return messages[i].textContent?.trim() || messages[i].content.trim();
    }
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
    async (id: string) => {
      const { store, runs, workspaces, environment, indexedWorkspaces, settings, t } = latest.current;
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
      patchRoutine(id, { lastStatus: "running", lastChatId: chatId, lastRunAt: now });
      const git = workspace.rootPath
        ? await window.draggy?.git?.status(workspace.id).catch(swallowed("app", "without an answer the routine runs without the git tools"))
        : undefined;
      runs.setChatContext(chatId, {
        workspaceId: workspace.id,
        environment: environmentFor(environment, workspace, isProject(workspace), settings.libraryEnabled && indexedWorkspaces.includes(workspace.id), Boolean(git?.available && git.isRepo)),
        // The most a routine may do is the mode saved on it. Nobody answers a prompt, so a call that
        // needs approval is refused.
        permission: { mode: isProject(workspace) ? routine.permissionMode : narrowPermission("turbo", routine.permissionMode), grants: [], rules: rulesFor(settings.permissionRules, workspace, workspaces) },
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
      for (const routine of dueRoutines(routinesRef.current, Date.now(), running.current)) void startRoutine(routine.id);
      timer = setTimeout(tick, msToNextMinute(Date.now()));
    };
    tick();
    return () => clearTimeout(timer);
  }, [input.ready, startRoutine]);

  // Paired devices.
  const chatMap = useRef<ChatMap | null>(null);
  const promptQueues = useRef(new Map<string, RemotePrompt[]>());
  const activePrompts = useRef(new Set<string>());
  const remoteTurns = useRef(new Map<string, number>());
  const remoteWorkspaces = useRef(new Map<string, string>());
  const remoteReplies = useRef(new Map<string, RemoteReply>());
  const remoteFinalizing = useRef(new Set<string>());
  const remoteReady = useRef(false);
  const remotePendingMessages = useRef(new Map<string, RemoteDeviceMessage[]>());
  const remoteDrain = useRef<((deviceId: string) => void) | null>(null);
  const loadMap = (): ChatMap => {
    chatMap.current ??= readChatMap(localStorage.getItem(CHAT_MAP_KEY));
    return chatMap.current;
  };
  const saveMap = (map: ChatMap) => {
    chatMap.current = map;
    writeLocalStorage(CHAT_MAP_KEY, JSON.stringify(map));
  };

  useEffect(() => {
    const remote = window.draggy?.remote;
    if (!remote || !input.ready) return;
    const api = remote;
    const replies = remoteReplies.current;
    const queues = promptQueues.current;
    const turns = remoteTurns.current;
    const active = activePrompts.current;
    const finalizing = remoteFinalizing.current;
    const pendingMessages = remotePendingMessages.current;
    const finalTimers = new Set<ReturnType<typeof setTimeout>>();
    let disposed = false;
    let statusReady = false;
    let liveStatusSeen = false;
    let lastStatus: Awaited<ReturnType<typeof api.status>> | null = null;
    // Which device each open approval was sent to. Only that device may answer it.
    const asked = new Map<string, string>();

    const tell = (deviceId: string, message: RemoteAppMessage) =>
      void api.send(deviceId, message).catch(swallowed("remote", "a device that went away misses this message"));

    const clearReply = (deviceId: string) => {
      const pending = replies.get(deviceId);
      if (pending?.timer) clearTimeout(pending.timer);
      replies.delete(deviceId);
    };

    const cancelDevice = (deviceId: string) => {
      active.delete(deviceId);
      finalizing.delete(deviceId);
      queues.delete(deviceId);
      pendingMessages.delete(deviceId);
      turns.set(deviceId, (turns.get(deviceId) ?? 0) + 1);
      clearReply(deviceId);
      for (const [approvalId, owner] of asked) {
        if (owner === deviceId) {
          asked.delete(approvalId);
          latest.current.runs.answerApproval(approvalId, "no");
        }
      }
      const chatId = loadMap()[deviceId];
      if (chatId) {
        latest.current.runs.stop(chatId);
        latest.current.runs.setChatContext(chatId, null);
      }
    };

    const flushReply = (deviceId: string, turn: number) => {
      const pending = replies.get(deviceId);
      if (!pending || pending.turn !== turn) return;
      if (pending.timer) clearTimeout(pending.timer);
      pending.timer = undefined;
      // The first complete snapshot starts a bubble; later snapshots replace that bubble.
      const reset = !pending.started;
      pending.started = true;
      tell(deviceId, { t: "replySnapshot", text: pending.text, reset });
    };

    const drainQueued = (deviceId: string) => {
      if (active.has(deviceId) || finalizing.has(deviceId)) return;
      const queued = queues.get(deviceId);
      const next = queued?.[0];
      if (!next) {
        queues.delete(deviceId);
        return;
      }
      if (latest.current.runs.running.includes(next.chatId) || latest.current.store.getSession(next.chatId)?.isGenerating) return;
      queued.shift();
      if (!queued.length) queues.delete(deviceId);
      startPrompt(deviceId, next);
    };
    remoteDrain.current = drainQueued;

    function startPrompt(deviceId: string, prompt: RemotePrompt) {
      if (active.has(deviceId) || finalizing.has(deviceId)) return;
      const { runs, workspaces, environment, indexedWorkspaces, settings, t } = latest.current;
      const workspace = workspaces.find((one) => one.id === prompt.workspaceId && isProject(one));
      if (!workspace) {
        tell(deviceId, { t: "notice", text: t("noProjectsYet") });
        tell(deviceId, { t: "status", working: false });
        drainQueued(deviceId);
        return;
      }
      active.add(deviceId);
      const turn = (turns.get(deviceId) ?? 0) + 1;
      turns.set(deviceId, turn);
      clearReply(deviceId);
      const chatId = prompt.chatId;
      const begin = () => {
        runs.setChatContext(chatId, context);
        runs.send(chatId, prompt.text);
      };
      const context: ChatContext = {
        workspaceId: workspace.id,
        environment: environmentFor(environment, workspace, prompt.code, settings.libraryEnabled && indexedWorkspaces.includes(workspace.id)),
        permission: { mode: "ask", grants: [], rules: rulesFor(settings.permissionRules, workspace, workspaces) },
        endsWithTurn: true,
        onUpdate: (reply) => {
          if (disposed || (turns.get(deviceId) ?? 0) !== turn) return;
          const previous = replies.get(deviceId);
          if (!previous || previous.chatId !== chatId || previous.turn !== turn) {
            replies.set(deviceId, { chatId, turn, text: reply, started: false });
            flushReply(deviceId, turn);
            return;
          }
          previous.text = reply;
          if (previous.timer) clearTimeout(previous.timer);
          previous.timer = setTimeout(() => flushReply(deviceId, turn), 250);
        },
        onApproval: (approval) => {
          if (loadMap()[deviceId] !== chatId) {
            runs.answerApproval(approval.id, "no");
            return;
          }
          asked.set(approval.id, deviceId);
          void api
            .send(deviceId, { t: "approval", id: approval.id, text: approvalText(approval, { ask: t("remoteAllowAsk") }) })
            .then((result) => {
              if (!result.success) runs.answerApproval(approval.id, "no");
            })
            .catch(() => runs.answerApproval(approval.id, "no"));
        },
        onEnded: () => {
          if (disposed || (turns.get(deviceId) ?? 0) !== turn) return;
          finalizing.add(deviceId);
          const timer = setTimeout(() => {
            finalTimers.delete(timer);
            if (disposed || (turns.get(deviceId) ?? 0) !== turn) return;
            const target = deviceOf(loadMap(), chatId);
            runs.setChatContext(chatId, null);
            const text = lastReply(latest.current.store.getSession(chatId)) || latest.current.t("remoteNoReply");
            if (!target) {
              finalizing.delete(deviceId);
              active.delete(deviceId);
              drainQueued(deviceId);
              return;
            }
            if (target !== deviceId) {
              tell(target, { t: "status", working: false });
              tell(target, { t: "replySnapshot", text, reset: true });
              finalizing.delete(deviceId);
              active.delete(deviceId);
              drainQueued(deviceId);
              return;
            }
            const pending = replies.get(deviceId);
            if (pending?.chatId === chatId && pending.turn === turn) pending.text = text;
            else replies.set(deviceId, { chatId, turn, text, started: false });
            tell(target, { t: "status", working: false });
            flushReply(target, turn);
            finalizing.delete(deviceId);
            active.delete(deviceId);
            drainQueued(deviceId);
          }, 150);
          finalTimers.add(timer);
        },
      };
      tell(deviceId, { t: "status", working: true });
      const { store } = latest.current;
      if (!store.getSession(chatId)?.unloaded) return begin();
      void store.loadChat(chatId).then((loaded) => {
        if (disposed || (turns.get(deviceId) ?? 0) !== turn) return;
        if (loaded) return begin();
        active.delete(deviceId);
        tell(deviceId, { t: "notice", text: latest.current.t("remoteChatNotRead") });
        tell(deviceId, { t: "status", working: false });
        drainQueued(deviceId);
      });
    }

    const handleMessage = ({ deviceId, message }: { deviceId: string; message: RemoteDeviceMessage }) => {
      if (disposed) return;
      if (!statusReady) {
        const queued = pendingMessages.get(deviceId) ?? [];
        queued.push(message);
        pendingMessages.set(deviceId, queued);
        return;
      }
      const { store, runs, workspaces, settings, t } = latest.current;
      const map = loadMap();

      if (message.t === "answer") {
        if (asked.get(message.id) !== deviceId) return;
        asked.delete(message.id);
        runs.answerApproval(message.id, answerFor(message.allow));
        return;
      }
      if (message.t === "stop") {
        cancelDevice(deviceId);
        tell(deviceId, { t: "status", working: false });
        tell(deviceId, { t: "notice", text: t("remoteStopped") });
        return;
      }

      const fresh = message.t === "new";
      const text = message.text ?? "";
      const assigned = remoteWorkspaces.current.get(deviceId) ?? settings.remoteWorkspaceId;
      const assignedWorkspace = workspaces.find((one) => one.id === assigned && isProject(one));
      if (fresh) cancelDevice(deviceId);
      const resolved = resolveChat(map, deviceId, generateId(), fresh);
      const chatId = resolved.chatId;
      const existingWorkspace = store.getSession(chatId)?.workspaceId;
      const workspace = workspaces.find((one) => one.id === existingWorkspace && isProject(one)) ?? assignedWorkspace;
      if (!workspace) {
        tell(deviceId, { t: "notice", text: t("noProjectsYet") });
        tell(deviceId, { t: "status", working: false });
        return;
      }
      if (resolved.created) {
        const old = map[deviceId];
        if (old && old !== chatId) runs.stop(old);
        saveMap(resolved.map);
        store.addSession({
          id: chatId,
          workspaceId: workspace.id,
          title: text.trim() ? titleFromContent(text, t("remoteChatTitle")) : t("remoteChatTitle"),
          messages: [],
          updatedAt: Date.now(),
          isGenerating: false,
        });
      }
      if (fresh) tell(deviceId, { t: "notice", text: t("remoteNewChat") });
      if (!text.trim()) {
        tell(deviceId, { t: "status", working: false });
        return;
      }
      const explicitMode = message.code === true || message.code === false;
      const prompt: RemotePrompt = {
        text,
        code: explicitMode ? message.code === true : settings.remoteMode === "code",
        chatId,
        workspaceId: workspace.id,
      };
      if (active.has(deviceId) || finalizing.has(deviceId) || runs.running.includes(chatId) || store.getSession(chatId)?.isGenerating) {
        const queued = queues.get(deviceId) ?? [];
        queued.push(prompt);
        queues.set(deviceId, queued);
      } else {
        startPrompt(deviceId, prompt);
      }
    };

    const replayPending = () => {
      for (const [deviceId, messages] of pendingMessages) {
        pendingMessages.delete(deviceId);
        for (const message of messages) handleMessage({ deviceId, message });
      }
    };

    const applyStatus = (status: Awaited<ReturnType<typeof api.status>>) => {
      if (disposed) return;
      lastStatus = status;
      const devices = status?.devices ?? [];
      remoteWorkspaces.current = new Map(
        devices.flatMap((device) => (device.workspaceId ? [[device.id, device.workspaceId]] : [])),
      );
      statusReady = true;
      remoteReady.current = true;
      const paired = devices.map((device) => device.id);
      const known = new Set([...active, ...finalizing, ...queues.keys(), ...replies.keys(), ...pendingMessages.keys()]);
      for (const deviceId of known) if (!paired.includes(deviceId)) cancelDevice(deviceId);
      const map = loadMap();
      const kept = keepPaired(map, paired);
      if (Object.keys(kept).length !== Object.keys(map).length) saveMap(kept);
      replayPending();
      for (const deviceId of paired) drainQueued(deviceId);
    };

    const offMessage = api.onMessage(handleMessage);
    const offStatus = api.onStatus((status) => {
      liveStatusSeen = true;
      applyStatus(status);
    });
    void api.status()
      .then((status) => {
        // A live event may already have supplied a newer snapshot while this request was in flight.
        if (!liveStatusSeen) applyStatus(status);
      })
      .catch((error: unknown) => {
        swallowed("remote", "initial remote status is unavailable")(error);
        if (disposed) return;
        if (lastStatus) applyStatus(lastStatus);
        else {
          statusReady = true;
          remoteReady.current = true;
          replayPending();
        }
      });

    return () => {
      disposed = true;
      remoteReady.current = false;
      for (const timer of finalTimers) clearTimeout(timer);
      finalTimers.clear();
      for (const pending of replies.values()) if (pending.timer) clearTimeout(pending.timer);
      replies.clear();
      queues.clear();
      turns.clear();
      active.clear();
      finalizing.clear();
      pendingMessages.clear();
      remoteWorkspaces.current.clear();
      remoteDrain.current = null;
      if (typeof offMessage === "function") offMessage();
      if (typeof offStatus === "function") offStatus();
    };
  }, [input.ready]);

  useEffect(() => {
    if (!input.ready || !window.draggy?.remote) return;
    const runningChats = new Set(input.runs.running);
    for (const [deviceId, queued] of promptQueues.current) {
      if (queued.some((prompt) => !runningChats.has(prompt.chatId))) remoteDrain.current?.(deviceId);
    }
  }, [input.ready, input.runs.running]);

  return { startRoutine };
}

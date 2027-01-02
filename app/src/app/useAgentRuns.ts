import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { createTaskManager } from "../agent/taskManager";
import { createCoreTaskManager, type CoreSessionWriter } from "../agent/coreTaskManager";
import type { CompactOutcome, TaskHost, TaskManager } from "../agent/taskManager";
import type { ToolEnvironment } from "../tools/registry";
import type { ModelRole } from "./modelRoles";
import type { Grant } from "../agent/permissions";
import type {
  ApprovalAnswer,
  UserReply,
  AppSettings,
  ChatSession,
  MessageVersion,
  PermissionMode,
  QueuedMessage,
} from "../types";
import { swallowed } from "../logger";
import { listAllModels } from "../ai/providers";
import { onProvidersChange } from "../providers/useProviders";
import { turnPricer } from "../stats/pricing";
import { commandPlace, setUpSandbox, whenSetUp } from "./sandbox";
import { budgetVerdict } from "../stats/budgetGuard";
import { recheckSandbox } from "./sandbox";

interface AgentRunsInput {
  model: string | null;
  /** The model a background role (plan turn, summary) runs on. */
  resolveRole?: (role: ModelRole) => string;
  settings: AppSettings;
  /** The instructions of a Chat project. */
  projectInstructions?: (workspaceId: string) => string | undefined;
  environment: ToolEnvironment;
  workspaceId: string;
  permission: { mode: PermissionMode; grants: Grant[]; rules?: import("../types").PermissionRule[] };
  projectModes?: Record<string, PermissionMode>;
  /** Keeps a permission for the workspace, past the task that asked for it. */
  onGrant: (grant: Grant) => void;
  /** A turn that finished on its own, so the window can say so. */
  onFinished: (chatId: string, failed: boolean) => void;
  t: (key: string) => string;
  getSession: (chatId: string) => ChatSession | undefined;
  /** Reads a chat's messages when they are still on disk. */
  loadChat?: (chatId: string) => Promise<ChatSession | undefined>;
  addSession: (session: ChatSession) => void;
  updateSession: (
    chatId: string,
    updater: (session: ChatSession) => ChatSession,
  ) => void;
  patchActiveMessage: (
    chatId: string,
    patch: Partial<MessageVersion>,
    sessionPatch?: Partial<ChatSession>,
    messageId?: string,
  ) => void;
  /** Set when the window loaded on the "core" runtime: Rust runs the chats and writes them through this. */
  core?: CoreSessionWriter;
}

export interface AgentRuns {
  /** Ids of the conversations with a turn in flight right now. */
  running: string[];
  send: TaskManager["send"];
  regenerate: TaskManager["regenerate"];
  editMessage: TaskManager["editMessage"];
  switchVersion: (
    chatId: string,
    messageIndex: number,
    versionIndex: number,
  ) => void;
  rewindTo: TaskManager["rewindTo"];
  continueGeneration: TaskManager["continueGeneration"];
  resumeResearch: TaskManager["resumeResearch"];
  dismissOutOfContext: (chatId: string) => void;
  answerApproval: (approvalId: string, answer: ApprovalAnswer) => void;
  setChatContext: TaskManager["setChatContext"];
  turnBaseOf: TaskManager["turnBaseOf"];
  setProjectMode?: TaskManager["setProjectMode"];
  getQueues?: TaskManager["queues"];
  keepDevices?: TaskManager["keepDevices"];
  isRunning?: TaskManager["isRunning"];
  answerQuestion: (questionId: string, reply: UserReply | null) => void;
  /** Folds the older conversation into notes now. */
  compact: (chatId: string) => Promise<CompactOutcome>;
  /** What the model counts for the next turn of a conversation, draft included. */
  measure: TaskManager["measure"];
  stop: (chatId: string) => void;
  forget: TaskManager["forget"];
  stopAll: () => void;
  /** Messages waiting for each conversation's turn to end. */
  queues: Record<string, QueuedMessage[]>;
  /** Notes each running turn has not read yet. */
  pendingSteers: Record<string, string[]>;
  enqueue: TaskManager["enqueue"];
  editQueued: TaskManager["editQueued"];
  removeQueued: TaskManager["removeQueued"];
  restoreQueued: TaskManager["restoreQueued"];
  moveQueued: TaskManager["moveQueued"];
  sendQueuedNow: TaskManager["sendQueuedNow"];
  steer: TaskManager["steer"];
  unsteer: TaskManager["unsteer"];
  sendNow: TaskManager["sendNow"];
  appendMessage: TaskManager["appendMessage"];
}

/** Counts how often each chat was stopped, so a call still waiting for its chat to load is stopped with it. */
function countStops() {
  const chats = new Map<string, number>();
  let every = 0;
  let paired: string[] | null = null;
  return {
    pair: (list: string[]) => void (paired = list),
    paired: () => paired,
    of: (chatId: string) => every + (chats.get(chatId) ?? 0),
    add: (chatId: string) => void chats.set(chatId, (chats.get(chatId) ?? 0) + 1),
    addAll: () => void (every += 1),
  };
}

/** The task manager wired to React: created once and re-pointed each render, so its handlers keep
 * one identity yet never read a stale model. */
export function useAgentRuns(input: AgentRunsInput): AgentRuns {
  // Until the providers' listing loads, every model counts as local and waits its turn.
  const [cloud, setCloud] = useState<ReadonlySet<string>>(() => new Set());
  useEffect(() => {
    let live = true;
    const load = () =>
      void listAllModels()
        .then((groups) => {
          if (live) setCloud(new Set(groups.flatMap((group) => group.models.filter((model) => model.cloud).map((model) => model.ref))));
        })
        .catch(swallowed("app", "unlisted models wait their turn like local ones"));
    load();
    const stop = onProvidersChange(load);
    return () => {
      live = false;
      stop();
    };
  }, []);

  const host: TaskHost = {
    getModel: () => input.model,
    getRoleModel: (role) => input.resolveRole?.(role) || null,
    getSettings: () => input.settings,
    getProjectInstructions: (workspaceId) => input.projectInstructions?.(workspaceId),
    getEnvironment: () => input.environment,
    getWorkspaceId: () => input.workspaceId,
    getPermission: () => input.permission,
    getProjectModes: input.projectModes ? () => input.projectModes! : undefined,
    onGrant: (grant) => input.onGrant(grant),
    onFinished: (chatId, failed) => input.onFinished(chatId, failed),
    onTurnStart: recheckSandbox,
    onIdle: () => {
      void window.draggy?.browserAgent?.release().catch(swallowed("app", "the main process already logged this call"));
    },
    oneTurnAtATime: true,
    isCloud: (model) => cloud.has(model),
    listCloud: () => [...cloud],
    getSession: input.getSession,
    loadChat: input.loadChat,
    addSession: input.addSession,
    updateSession: input.updateSession,
    patchActiveMessage: input.patchActiveMessage,
    recordMetrics: (row) => {
      void window.draggy?.metrics?.record(row).catch(swallowed("app", "the main process already logged this call"));
    },
    priceTurn: (model, metrics) => turnPricer.price(model, metrics),
    checkBudget: (model, running) => budgetVerdict(model, input.settings.budgets, running),
    commandPlace,
    sandboxSettled: whenSetUp,
    setUpSandbox,
    t: input.t,
  };

  // Which manager runs the chats is decided once, when the window loads.
  const [manager] = useState<TaskManager>(() => (input.core ? createCoreTaskManager(host, input.core) : createTaskManager(host)));

  // In an effect, so a manager StrictMode makes twice and throws one away never listens: one window, one manager.
  useEffect(() => manager.start?.(), [manager]);

  useEffect(() => {
    manager.configure(host);
  });

  const running = useSyncExternalStore(manager.subscribe, manager.running);
  const queues = useSyncExternalStore(manager.subscribeQueues, manager.queues);
  const pendingSteers = useSyncExternalStore(manager.subscribeSteers, manager.pendingSteers);

  const [stops] = useState(countStops);
  const { getSession, loadChat } = input;
  return useMemo(() => {
    /** A turn reads the whole chat, so one still on disk is read first. `unread` answers for one that cannot be. */
    const onceLoaded =
      <Args extends [chatId: string, ...rest: unknown[]], Result>(
        call: (...args: Args) => Result,
        unread: NoInfer<Awaited<Result>>,
        afterRead?: (...args: Args) => Result,
        /** Where the arguments name the paired device that asks. */
        deviceAt?: number,
      ) =>
      (...args: Args): Result => {
        if (!loadChat || !getSession(args[0])?.unloaded) return call(...args);
        const [chatId] = args;
        const before = stops.of(chatId);
        const pairedBefore = stops.paired();
        return loadChat(chatId).then((chat) => {
          // A device unpaired during the read starts nothing.
          const paired = stops.paired();
          const device = deviceAt === undefined ? undefined : args[deviceAt];
          const revoked = typeof device === "string" && paired !== pairedBefore && !paired?.includes(device);
          return chat && !revoked && stops.of(chatId) === before ? (afterRead ?? call)(...args) : unread;
        }) as Result;
      };
    const stopping = (call: (chatId: string) => void) => (chatId: string) => {
      stops.add(chatId);
      call(chatId);
    };
    /** A second message sent while the chat was read finds the first one's turn running, and goes after it. */
    const sendInOrder: TaskManager["send"] = (chatId, content, attachments, typedText, agent, deviceId) =>
      manager.isRunning(chatId)
        ? manager.enqueue(chatId, content, attachments, typedText, agent, deviceId)
        : manager.send(chatId, content, attachments, typedText, agent, deviceId);
    return {
      running,
      // False says the chat was stopped or unread before the turn could start.
      send: onceLoaded(manager.send as (...args: Parameters<TaskManager["send"]>) => void | false, false, sendInOrder, 5),
      regenerate: onceLoaded(manager.regenerate, undefined, undefined, 2),
      editMessage: onceLoaded(manager.editMessage, false, undefined, 3),
      switchVersion: onceLoaded(manager.switchVersion, undefined),
      rewindTo: onceLoaded(manager.rewindTo, false),
      continueGeneration: onceLoaded(manager.continueGeneration, undefined, undefined, 1),
      resumeResearch: onceLoaded(manager.resumeResearch, undefined),
      dismissOutOfContext: manager.dismissOutOfContext,
      answerApproval: manager.answerApproval,
      setChatContext: manager.setChatContext,
      turnBaseOf: manager.turnBaseOf,
      setProjectMode: manager.setProjectMode,
      getQueues: manager.queues,
      keepDevices:
        manager.keepDevices &&
        ((paired: string[]) => {
          stops.pair(paired);
          manager.keepDevices!(paired);
        }),
      isRunning: manager.isRunning,
      answerQuestion: manager.answerQuestion,
      compact: onceLoaded(manager.compact, "failed"),
      measure: onceLoaded(manager.measure, null),
      stop: stopping(manager.stop),
      forget: stopping(manager.forget),
      stopAll: () => {
        stops.addAll();
        manager.stopAll();
      },
      queues,
      pendingSteers,
      enqueue: onceLoaded(manager.enqueue, undefined, undefined, 5),
      editQueued: manager.editQueued,
      removeQueued: manager.removeQueued,
      restoreQueued: manager.restoreQueued,
      moveQueued: manager.moveQueued,
      sendQueuedNow: onceLoaded(manager.sendQueuedNow, undefined),
      steer: onceLoaded(manager.steer, undefined),
      unsteer: manager.unsteer,
      sendNow: onceLoaded(manager.sendNow, undefined),
      appendMessage: manager.appendMessage && onceLoaded(manager.appendMessage, undefined),
    };
  }, [running, queues, pendingSteers, manager, getSession, loadChat, stops]);
}

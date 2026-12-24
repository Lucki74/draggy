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
  environment: ToolEnvironment;
  workspaceId: string;
  permission: { mode: PermissionMode; grants: Grant[]; rules?: import("../types").PermissionRule[] };
  projectModes?: Record<string, PermissionMode>;
  /** Keeps a permission for the workspace, past the task that asked for it. */
  onGrant: (grant: Grant) => void;
  /** A turn that finished on its own, so the window can say so. */
  onFinished: (chatId: string) => void;
  t: (key: string) => string;
  getSession: (chatId: string) => ChatSession | undefined;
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
  setProjectMode?: TaskManager["setProjectMode"];
  getQueues?: TaskManager["queues"];
  revokeDevice?: TaskManager["revokeDevice"];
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
  moveQueued: TaskManager["moveQueued"];
  sendQueuedNow: TaskManager["sendQueuedNow"];
  steer: TaskManager["steer"];
  unsteer: TaskManager["unsteer"];
  sendNow: TaskManager["sendNow"];
  appendMessage: TaskManager["appendMessage"];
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
    getEnvironment: () => input.environment,
    getWorkspaceId: () => input.workspaceId,
    getPermission: () => input.permission,
    getProjectModes: input.projectModes ? () => input.projectModes! : undefined,
    onGrant: (grant) => input.onGrant(grant),
    onFinished: (chatId) => input.onFinished(chatId),
    onTurnStart: recheckSandbox,
    onIdle: () => {
      void window.draggy?.browserAgent?.release().catch(swallowed("app", "the main process already logged this call"));
    },
    oneTurnAtATime: true,
    isCloud: (model) => cloud.has(model),
    listCloud: () => [...cloud],
    getSession: input.getSession,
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

  return useMemo(
    () => ({
      running,
      send: manager.send,
      regenerate: manager.regenerate,
      editMessage: manager.editMessage,
      switchVersion: manager.switchVersion,
      rewindTo: manager.rewindTo,
      continueGeneration: manager.continueGeneration,
      resumeResearch: manager.resumeResearch,
      dismissOutOfContext: manager.dismissOutOfContext,
      answerApproval: manager.answerApproval,
      setChatContext: manager.setChatContext,
      setProjectMode: manager.setProjectMode,
      getQueues: manager.queues,
      revokeDevice: manager.revokeDevice,
      isRunning: manager.isRunning,
      answerQuestion: manager.answerQuestion,
      compact: manager.compact,
      measure: manager.measure,
      stop: manager.stop,
      forget: manager.forget,
      stopAll: manager.stopAll,
      queues,
      pendingSteers,
      enqueue: manager.enqueue,
      editQueued: manager.editQueued,
      removeQueued: manager.removeQueued,
      moveQueued: manager.moveQueued,
      sendQueuedNow: manager.sendQueuedNow,
      steer: manager.steer,
      unsteer: manager.unsteer,
      sendNow: manager.sendNow,
      appendMessage: manager.appendMessage,
    }),
    [running, queues, pendingSteers, manager],
  );
}

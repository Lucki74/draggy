import { foldWindow, getModelInfo, growContext, nextContextSize, peekContextSize } from "../llama";

import { isRemote } from "../ai/providers";
import { temporaryEnvironment, temporarySettings } from "../chat/temporaryChat";
import { generateId, titleFromContent } from "../utils";
import {
  compactionSurvives,
  conversationTexts,
  foldedTokens,
  planCompaction,
  planManualCompaction,
  runCompaction,
} from "./compaction";
import { keepToolResults } from "./contextFit";
import { compactBudgetChars } from "./contextBreakdown";
import { charsPerTokenOf } from "./tokenCount";
import { measureTurn, runAgentTurn } from "./agentLoop";
import { runWithQuietRetry } from "./retry";
import { createHookRunner, hookNoticeText } from "./hookRunner";
import { sanitizeHookEntries } from "./hooks";
import { turnProjectHooks } from "./projectHooks";
import type { AgentHost, ApprovalRequest, ContextMeasurement, OutOfContextInfo, TurnInput } from "./agentLoop";
import { budgetText, runningSpend, type BudgetStop, type RunningSpend } from "../stats/budgetGuard";
import { budgetShown } from "../stats/budget";
import { setLiveTurn } from "./liveTurn";
import { describeEnded } from "../tools/tasks";
import { autoContinueWindow } from "./autoContinue";
import { isSlowModel } from "../slowMode";
import { workspaceIdOf } from "../workspaces";
import { logRendererError, logRendererEvent, logSwallow, newCorrelationId, swallowed } from "../logger";
import type { CommandSandbox, ToolEnvironment } from "../tools/registry";
import type { Grant } from "./permissions";
import type {
  ApprovalAnswer,
  UserReply,
  AppSettings,
  Attachment,
  ChatSession,
  CompactionState,
  FoldMarker,
  Message,
  MessageVersion,
  MetricRow,
  PermissionMode,
  QueuedMessage,
  SearchStep,
  TurnCost,
  TurnErrorKind,
  TurnMetrics,
  TurnSettings,
} from "../types";
import type { GenerationMetrics } from "../llama";
import { lateWrites, stopReply } from "./stoppedReply";
import { DRAFT_ID, classifyTurnError, editAt, modelHistory, promoteShown, retryAt, switchAt } from "./turnHistory";
import { rewindCut } from "../chat/rewind";
import { withChildCosts } from "../stats/pricing";
import { readFiles, withFiles } from "./queuedFiles";
import { loadQueues, saveQueue } from "./turnQueue";
import { SKILL_DRAFT_DONE_EVENT, buildDraftSource, shouldOfferSkillDraft } from "./skillDraft";
import { narrowPermission, type AgentTurn } from "../chat/agentPolicy";
import { applyPersona, applyPersonaToEnvironment, personaOf } from "../chat/personas";
import { noLimitsOf } from "../noLimits/chatFlag";
import { presetIdOf, samplingFor } from "../ai/sampling";
import { rateCommand } from "./riskModel";

/** Running turns, keyed by conversation, so a turn belongs to its chat rather than the screen: it
 * keeps going elsewhere, and several can run at once. */

/** What the manager needs from the app around it. No React in here. */
export interface TaskHost {
  getModel: () => string | null;
  getSettings: () => AppSettings;
  getEnvironment: () => ToolEnvironment;
  /** The workspace a conversation started now belongs to. */
  getWorkspaceId: () => string;
  /** How much a turn may do here, and what the user has already allowed. */
  /** The resolved model for a background role, or null to use the active model. */
  getRoleModel?: (role: "plan" | "summary") => string | null;
  getPermission: () => { mode: PermissionMode; grants: Grant[]; rules?: import("../types").PermissionRule[] };
  /** The instructions of a Chat project, as they are now. */
  getProjectInstructions?: (workspaceId: string) => string | undefined;
  /** Live mode of every project, so off-screen chats still hear of stricter modes. */
  getProjectModes?: () => Record<string, PermissionMode>;
  /** A permission to keep for this workspace, beyond the task that asked. */
  onGrant: (grant: Grant) => void;
  /** A turn that ended on its own, for a conversation nobody may be watching. */
  onFinished?: (chatId: string, failed: boolean) => void;
  /** Every turn is over, so nothing is still driving the Browser pane. */
  onIdle?: () => void;
  /** A turn starts with the environment as known now; this may look again in the background for the next one. */
  onTurnStart?: () => void;
  /** One model answers one chat at a time, so a second chat's message waits its turn. */
  oneTurnAtATime?: boolean;
  /** Whether a model runs in the cloud, as its provider lists it. Every other model waits its turn. */
  isCloud?: (model: string) => boolean;
  /** The models `isCloud` answers yes for, for a manager that decides in Rust. */
  listCloud?: () => readonly string[];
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
  /** A finished turn, for the statistics page. Kept on this machine. */
  recordMetrics?: (row: MetricRow) => void;
  /** Who paid for a finished turn and what it cost, from its token split. */
  priceTurn?: (model: string, metrics: GenerationMetrics) => Promise<TurnCost>;
  /** The limit that stops a new send through this model, or null to go ahead. Only a paid cloud model can be stopped.
   * `running` is what the turn under way has spent and not yet saved, per model. */
  checkBudget?: (model: string, running?: readonly RunningSpend[]) => Promise<BudgetStop | null>;
  /** Where a turn's commands run, for its own permission mode; undefined while that cannot be known. */
  commandPlace?: (yolo: boolean) => Promise<CommandSandbox | undefined>;
  /** Resolves when the sandbox setup that is running ends. */
  sandboxSettled?: () => Promise<void>;
  /** Runs the sandbox setup the user chose on a command's card. */
  setUpSandbox?: () => Promise<void>;
  t: (key: string) => string;
}

/** Where one chat runs when that is not the workspace on screen: a routine's project. The chat keeps this for as long as it is set. */
export interface ChatContext {
  workspaceId?: string;
  environment?: ToolEnvironment;
  /** How much a turn may do here. A chat with a context never reads the mode of the workspace on screen. */
  permission?: { mode: PermissionMode; grants: Grant[]; rules?: import("../types").PermissionRule[] };
  /** Reads permission when each turn starts and follows live mode switches, unlike a fixed `permission`. */
  getPermission?: () => { mode: PermissionMode; grants: Grant[]; rules?: import("../types").PermissionRule[] };
  /** The model for this chat, else the active one. */
  model?: string | null;
  /** The settings of its own project and mode, else those of the workspace on screen. */
  settings?: AppSettings;
  /** Nobody is there to answer: a call that needs approval is refused and a question is dismissed. */
  unattended?: boolean;
  /** A call waits on an answer. The answer comes back through `answerApproval` like any other. */
  onApproval?: (approval: ApprovalRequest, chatId: string) => void;
  /** The turn is over, stopped or not, or could not start for want of a model. `continuing` says the cut reply goes
   * straight on in a bigger window, under this same context. */
  onEnded?: (chatId: string, outcome: { aborted: boolean; failed: boolean; continuing?: boolean }) => void;
  /** The chat's last queued message was taken back, and no paired device's turn runs or waits here. */
  onQueueCleared?: (chatId: string) => void;
  /** The context lasts for one turn: `onEnded` clears it, before the chat's queue moves on, unless it is `continuing`. */
  endsWithTurn?: boolean;
}

/** The settings a chat's next turn starts with. The instructions are its own project's, whatever is on screen. */
export function settingsForChat(host: TaskHost, chatId: string, context?: ChatContext): TurnSettings {
  const settings = context?.settings ?? host.getSettings();
  const workspaceId = context?.workspaceId ?? host.getSession(chatId)?.workspaceId ?? host.getWorkspaceId();
  const projectInstructions = host.getProjectInstructions?.(workspaceId);
  return projectInstructions ? { ...settings, projectInstructions } : settings;
}

/** What a chat's turn starts from, whatever is on screen. */
export type TurnBase = Pick<TurnInput, "settings" | "environment" | "workspaceId">;

export function turnBase(host: TaskHost, chatId: string, context?: ChatContext): TurnBase {
  const settings = settingsForChat(host, chatId, context);
  const session = host.getSession(chatId);
  const persona = personaOf(settings, chatId, session);
  return {
    settings: applyPersona(settings, persona),
    environment: applyPersonaToEnvironment(context?.environment ?? host.getEnvironment(), persona),
    workspaceId: context?.workspaceId ?? session?.workspaceId ?? host.getWorkspaceId(),
  };
}

export interface RunOptions {
  /** Replace the last reply, keeping the old one as a version. */
  isRetry?: boolean;
  /** Carry on where a reply that ran out of room stopped. */
  isContinuation?: boolean;
  /** Let a running fold finish first. Only for turns that add to the conversation; a turn that
   * rewrites history cancels it, or the notes would be wrong. */
  waitForFold?: boolean;
  /** The file-defined agent this send runs as, if any. Its model and tools replace the chat's for this turn. */
  agent?: AgentTurn;
  /** An interrupted research run the turn carries on. */
  resumeResearchRunId?: string;
  /** The paired device that started this turn, if any. */
  deviceId?: string;
}

/** How a fold the user asked for went. */
export type CompactOutcome = "done" | "nothing" | "busy" | "failed";

export interface TaskManager {
  /** Point the manager at the current app state. Called after every render. */
  configure: (host: TaskHost) => void;
  run: (
    chatId: string,
    contextMessages: Message[],
    options?: RunOptions,
  ) => Promise<void>;
  send: (chatId: string, content: string, attachments?: Attachment[], typedText?: string, agent?: AgentTurn, deviceId?: string) => void;
  regenerate: (chatId: string, index?: number, deviceId?: string) => void;
  /** Rewords the user message at `messageIndex` and sends it. False while a turn runs or waits; the core runtime
   * answers once Rust has. */
  editMessage: (chatId: string, messageIndex: number, content: string, deviceId?: string) => boolean | Promise<boolean>;
  switchVersion: (
    chatId: string,
    messageIndex: number,
    versionIndex: number,
  ) => void;
  /** Cuts the chat at the user message at `messageIndex` as `rewindCut` lays it out. False while a turn runs or waits. */
  rewindTo: (chatId: string, messageIndex: number) => boolean | Promise<boolean>;
  continueGeneration: (chatId: string, deviceId?: string) => void;
  /** A turn that carries on an interrupted research run from its saved state, with `content` as the user's line. */
  resumeResearch: (chatId: string, runId: string, content: string) => void;
  dismissOutOfContext: (chatId: string) => void;
  /** Runs a chat in its own project and permission mode, or back on the screen's with null. */
  setChatContext: (chatId: string, context: ChatContext | null) => void;
  /** What a turn of the chat would start with now, in its own context and with its persona. */
  turnBaseOf: (chatId: string) => TurnBase;
  /** Updates one project's live mode without waiting for it to be shown on screen. */
  setProjectMode?: (workspaceId: string, mode: PermissionMode) => void;
  /** The user's answer to a call that was waiting on them. */
  answerApproval: (approvalId: string, answer: ApprovalAnswer) => void;
  /** The user's reply to a question the model asked, or null to dismiss it. */
  answerQuestion: (questionId: string, reply: UserReply | null) => void;
  /** Folds the older conversation into notes now, rather than waiting for the limit. */
  compact: (chatId: string) => Promise<CompactOutcome>;
  /** Starts listening to the main process, for a manager that does; the returned function stops. */
  start?: () => () => void;
  /** Asks the model how many tokens the next turn would take, draft included. Null when that
   * cannot be asked without cost; `allowLoad` lets it load the model, as typing does. */
  measure: (
    chatId: string,
    draft: string,
    attachments: Attachment[],
    options: { signal: AbortSignal; allowLoad: boolean },
  ) => Promise<ContextMeasurement | null>;
  stop: (chatId: string) => void;
  /** Stops a deleted chat and drops its queue, so nothing sends into it later. */
  forget: (chatId: string) => void;
  stopAll: () => void;
  isRunning: (chatId: string) => boolean;
  running: () => string[];
  subscribe: (listener: (running: string[]) => void) => () => void;
  /** Holds a message until the running turn ends, then sends it; sends at once when idle. */
  enqueue: (chatId: string, content: string, attachments?: Attachment[], typedText?: string, agent?: AgentTurn, deviceId?: string) => void;
  editQueued: (chatId: string, id: string, content: string, typedText?: string, agent?: AgentTurn) => void;
  removeQueued: (chatId: string, id: string) => void;
  /** Puts cleared messages back ahead of the queue, each once. They wait there: nothing is sent, and a chat that is gone stays gone. */
  restoreQueued: (chatId: string, items: QueuedMessage[]) => void;
  moveQueued: (chatId: string, id: string, offset: number) => void;
  /** Stops the turn if one runs and sends this queued message now. */
  sendQueuedNow: (chatId: string, id: string) => void;
  /** Stops the turns and drops the queued messages of every device that is no longer paired, seen since the start or not. */
  keepDevices?: (paired: string[]) => void;
  /** Hands a note to the running turn at its next step; sent as a message when nothing runs. */
  steer: (chatId: string, content: string) => void;
  /** Takes back a note the running turn has not read yet; false once it was read. */
  unsteer: (chatId: string, index: number) => boolean;
  /** Stops the running turn and sends this in its place. */
  sendNow: (chatId: string, content: string, attachments?: Attachment[], typedText?: string, agent?: AgentTurn) => void;
  /** A message written outside any turn, as Talk mode keeps a spoken one; only a manager whose chats Rust writes has
   * it. The first one starts the chat with `title`. */
  appendMessage?: (chatId: string, message: Message, title: string) => void;
  queues: () => Record<string, QueuedMessage[]>;
  subscribeQueues: (listener: () => void) => () => void;
  /** Notes handed to a running turn that its next step has not read yet. */
  pendingSteers: () => Record<string, string[]>;
  subscribeSteers: (listener: () => void) => () => void;
}

/** Which conversation, model and messages a measurement was for, so a turn sending exactly those
 * can start from it. */
/** How long a new turn waits for the one it replaced to let go before going ahead anyway. */
const UNWIND_WAIT_MS = 3000;
/** How long a turn waits to learn where commands run before it goes on without them. */
const PLACE_WAIT_MS = 5000;
/** How many times in a row a finished background task may start a turn without the user saying anything. */
const MAX_CONSECUTIVE_WAKES = 3;

const measuredFor = (model: string, messages: Message[]) => {
  const last = messages[messages.length - 1];
  const files = (last?.attachments ?? []).map((file) => `${file.name}:${file.content.length}`);
  return [model, messages.length, last?.role ?? "", last?.content ?? "", ...files].join("\n");
};

/** Characters the conversation and its notes may take before an automatic fold, measured against the chat's
 * model and the prompt parts its last turn sent. */
async function budgetFor(session: ChatSession, model: string, settings: AppSettings, charsPerToken: number): Promise<number> {
  const info = await getModelInfo(model).catch(swallowed("chat", "model info is optional", null));
  const maxContext = info?.contextLength ?? null;
  const loaded = peekContextSize(model, 0, maxContext, settings.fixedContextSize);
  const window = foldWindow(model, maxContext, settings.fixedContextSize, loaded);
  const parts = session.messages.findLast((message) => message.role === "assistant" && message.metrics?.breakdown)?.metrics?.breakdown;
  const fixed = parts ? parts.system + parts.tools + parts.memory + parts.skills + parts.loadedSkills : 0;
  return compactBudgetChars(window, settings.compactLimit ?? null, info?.cloud === true, fixed, charsPerToken);
}

/** The window's half of a fold: plans it on `session` and writes the summary with `model`. `onStarted` hears how many
 * tokens it folds once there is something to fold. The caller keeps the notes and the marker. */
export async function summarizeFold(input: {
  session: ChatSession;
  /** The chat's model, which counts the tokens. */
  active: string;
  model: string;
  settings: AppSettings;
  manual: boolean;
  signal: AbortSignal;
  onStarted: (tokens: number) => void;
}): Promise<{ compaction: CompactionState; tokens: number } | "nothing" | "failed"> {
  const { session, active, model, settings, manual, signal } = input;
  // A summary pass on a model under 3 tokens per second would hold the chat for minutes.
  if (!manual && (await isSlowModel(model))) return "nothing";
  const existing = session.compaction ?? null;
  const fixed = settings.fixedContextSize;
  const maxContext = (await getModelInfo(model).catch(swallowed("chat", "model info is optional", null)))?.contextLength ?? null;
  // The chat model's own count when its engine can give one, so a small window folds before it overflows.
  const charsPerToken = await charsPerTokenOf(active, conversationTexts(session.messages, existing), signal);

  const plan = manual
    ? planManualCompaction(session.messages, existing)
    : planCompaction(session.messages, {
        existing,
        budgetChars: await budgetFor(session, active, settings, charsPerToken),
      });

  if (!plan || signal.aborted) return "nothing";

  input.onStarted(foldedTokens(session.messages, plan, charsPerToken));

  const next = await runCompaction({
    model,
    windowTokens: foldWindow(model, maxContext, fixed, peekContextSize(model, 0, maxContext, fixed)),
    messages: session.messages,
    plan,
    existing,
    signal,
  });

  if (!next || signal.aborted) return "failed";
  // A fold that stopped partway counts only what it reached.
  const tokens = foldedTokens(session.messages, { foldFrom: plan.foldFrom, foldThrough: next.throughIndex }, charsPerToken);
  return { compaction: next, tokens };
}

export function createTaskManager(initialHost: TaskHost): TaskManager {
  let host = initialHost;
  let lastMeasurement: { chatId: string; key: string; measurement: ContextMeasurement } | null = null;

  const runs = new Map<string, AbortController>();
  /** The newest turn per conversation, kept after a stop so its last words still land. A turn that
   * is no longer the newest writes nothing. */
  const latest = new Map<string, AbortController>();
  /** Resolves once a turn has fully unwound, so the next one does not race it for the engine. */
  const settling = new Map<string, Promise<void>>();
  /** The reply each conversation's turn writes into. */
  const turnMessage = new Map<string, string>();
  /** Notes typed while a turn ran, waiting for its next step. */
  const steers = new Map<string, string[]>();
  /** The mode each project was last seen in, so a turn hears of a switch even with another project on screen. */
  const projectModes = new Map<string, PermissionMode>();
  let steerSnapshot: Record<string, string[]> = {};
  const steerListeners = new Set<() => void>();
  /** Chats whose message waits behind another chat's turn, with the reply that says so. */
  const parked = new Map<string, { replyId: string; stepId: string; agent?: AgentTurn; deviceId?: string }>();
  /** The paired device that started each running turn, if any. */
  const turnOwner = new Map<string, string>();
  /** The agent policy of each chat's latest turn, reapplied to its continuations and retries. */
  const chatAgent = new Map<string, AgentTurn | undefined>();
  const queueMap = new Map<string, QueuedMessage[]>(Object.entries(loadQueues()));
  let queueSnapshot: Record<string, QueuedMessage[]> = Object.fromEntries(queueMap);
  const queueListeners = new Set<() => void>();
  /** Done once the files queued in an earlier run are in the queues, or could not be read. */
  const filesRead = readFiles(queueSnapshot).then((files) => {
    if ([...queueMap.values()].flat().some((item) => item.filesUnread)) {
      for (const [chatId, queue] of queueMap) queueMap.set(chatId, withFiles(queue, files));
      publishQueues();
    }
    return files;
  });
  /** The devices paired now, once they are known. */
  let pairedDevices: string[] | null = null;
  const lastTurn = new Map<string, string>();
  /** Chats whose next send may go over budget: the user chose to continue anyway. */
  const overBudgetOk = new Set<string>();
  /** Chats whose next message waits for another chat's turn to end, oldest first. The model answers
   * one chat at a time. */
  const waitingTurn: string[] = [];
  /** Folds in flight. `started` flips once there is actually something being folded, which is when
   * a turn waiting on it has anything worth saying. */
  interface Fold {
    controller: AbortController;
    done: Promise<CompactOutcome>;
    started: boolean;
  }

  const folds = new Map<string, Fold>();
  const listeners = new Set<(running: string[]) => void>();

  /** Turns started by a finished background task since the user last wrote in each chat. */
  const wakes = new Map<string, number>();
  /** Chats where the user stopped the turn: a task ending does not start another one behind their back. */
  const stoppedByUser = new Set<string>();

  /** Calls waiting on the user. A turn is parked inside `runAgentTurn` until one of these is
   * answered, so stopping a conversation has to answer them too or the turn never ends. */
  const waiting = new Map<
    string,
    { chatId: string; answer: (answer: ApprovalAnswer) => void }
  >();

  const chatContexts = new Map<string, ChatContext>();
  /** Chats whose next message waits until their project is on screen again. */
  const heldForProject = new Set<string>();

  /** A turn without its own context takes the on-screen project's folder and mode, so it must not start elsewhere. */
  function inOtherProject(session: ChatSession): boolean {
    return !chatContexts.has(session.id) && workspaceIdOf(session) !== host.getWorkspaceId();
  }

  /** Chats being read from disk, or whose queued files are, before a turn starts in them. */
  const reading = new Set<string>();

  /** Reads a chat still on disk before its queue or a finished task starts a turn. False when its messages are here. */
  function readFirst(chatId: string): boolean {
    const session = host.getSession(chatId);
    const unloaded = Boolean(host.loadChat && session?.unloaded);
    if (!unloaded && !queueOf(chatId)[0]?.filesUnread) return false;
    if (reading.has(chatId)) return true;
    reading.add(chatId);
    void Promise.all([unloaded ? host.loadChat!(chatId) : session, filesRead])
      .then(([chat]) => {
        // Stopped meanwhile, or unreadable: what waits stays queued.
        if (!reading.delete(chatId) || !chat || runs.has(chatId)) return;
        startWaiting(chatId);
      })
      .catch((error: unknown) => {
        reading.delete(chatId);
        logSwallow("chat", error, "the queue waits for the next message");
      });
    return true;
  }

  /** Starts what a chat has waiting, or puts it in line while the engine is busy. */
  function startWaiting(chatId: string) {
    if (engineBusy() && holdsEngine([turnModel(chatId, queueOf(chatId)[0]?.agent) ?? ""])) waitForTurn(chatId);
    else if (!dispatchNext(chatId)) void wakeForEnded(chatId);
  }

  /** Starts what waited for the project now on screen. */
  function resumeHeld() {
    for (const chatId of [...heldForProject]) {
      const session = host.getSession(chatId);
      if (session && inOtherProject(session)) continue;
      heldForProject.delete(chatId);
      if (!session || runs.has(chatId)) continue;
      startWaiting(chatId);
    }
  }
  /** The models each running turn uses right now: its own, then any child's on another model. */
  const turnModels = new Map<string, string[]>();
  /** The local engine runs one model at a time, so a run holds it while any of its models is not a cloud one. */
  const holdsEngine = (models: string[]) => models.some((model) => !host.isCloud?.(model));
  const engineBusy = () => [...runs.keys()].some((id) => holdsEngine(turnModels.get(id) ?? []));

  const permissionOf = (chatId: string) => {
    const context = chatContexts.get(chatId);
    return context?.permission ?? context?.getPermission?.() ?? host.getPermission();
  };

  /** The model a turn of this chat runs: its agent's, else the plan model in plan mode, else the chat's or the active one. */
  function turnModel(chatId: string, agent?: AgentTurn): string | null {
    const context = chatContexts.get(chatId);
    const active = context?.model || host.getModel();
    if (!active) return null;
    const permission = permissionOf(chatId);
    // A plan turn runs on the plan model the host resolved, unless its chat names its own model.
    const planned = permission.mode === "plan" && !context?.model ? host.getRoleModel?.("plan") || active : active;
    return agent?.model ?? planned;
  }

  const baseSettingsOf = (chatId: string) => settingsForChat(host, chatId, chatContexts.get(chatId));
  const chatPersona = (chatId: string) => personaOf(baseSettingsOf(chatId), chatId, host.getSession(chatId));
  const settingsOf = (chatId: string) => applyPersona(baseSettingsOf(chatId), chatPersona(chatId));

  function setChatContext(chatId: string, context: ChatContext | null) {
    if (context) chatContexts.set(chatId, context);
    else chatContexts.delete(chatId);
  }

  function answerApproval(approvalId: string, answer: ApprovalAnswer) {
    const pending = waiting.get(approvalId);
    if (!pending) return;

    waiting.delete(approvalId);
    pending.answer(answer);
  }

  const asking = new Map<string, { chatId: string; answer: (reply: UserReply | null) => void }>();

  function answerQuestion(questionId: string, reply: UserReply | null) {
    const pending = asking.get(questionId);
    if (!pending) return;

    asking.delete(questionId);
    pending.answer(reply);
  }

  function refuseWaiting(chatId: string) {
    for (const [id, pending] of [...asking]) {
      if (pending.chatId !== chatId) continue;
      asking.delete(id);
      pending.answer(null);
    }
    for (const [id, pending] of [...waiting]) {
      if (pending.chatId !== chatId) continue;
      waiting.delete(id);
      pending.answer("no");
    }
  }

  /** Cached rather than rebuilt per call: this is what a subscriber compares against, and a fresh
   * array every time reads as a change that never settles. */
  let snapshot: string[] = [];

  const running = () => snapshot;

  function notify() {
    snapshot = [...runs.keys()];
    for (const listener of [...listeners]) listener(snapshot);
  }

  /** The reply a fold's marker sits under: the last one when the fold began. */
  function lastReplyId(session: ChatSession): string | null {
    for (let index = session.messages.length - 1; index >= 0; index--) {
      if (session.messages[index].role === "assistant") return session.messages[index].id;
    }
    return null;
  }

  function markFold(chatId: string, messageId: string | null, fold: FoldMarker | null) {
    if (!messageId) return;

    host.updateSession(chatId, (s) => ({
      ...s,
      messages: s.messages.map((message) => {
        if (message.id !== messageId) return message;
        if (fold) return { ...message, fold };

        const without = { ...message };
        delete without.fold;
        return without;
      }),
    }));
  }

  /** Folds older conversation into notes, in the idle gap after a turn or now when `manual`. A
   * marker under the last reply shows it running, then stays. */
  function compactChat(chatId: string, manual: boolean): Promise<CompactOutcome> {
    const inFlight = folds.get(chatId);
    if (inFlight) return inFlight.done;

    const active = host.getModel();
    if (!active) return Promise.resolve("nothing");
    // The summary model the host resolved folds the conversation, else the active model.
    const model = host.getRoleModel?.("summary") || active;

    const session = host.getSession(chatId);
    if (!session) return Promise.resolve("nothing");
    if (session.isGenerating || runs.has(chatId)) return Promise.resolve("busy");

    const fold = {
      controller: new AbortController(),
      started: false,
    } as Fold;

    folds.set(chatId, fold);

    fold.done = (async (): Promise<CompactOutcome> => {
      const { signal } = fold.controller;
      const replyId = lastReplyId(session);
      let marked = false;

      try {
        const folded = await summarizeFold({
          session,
          active,
          model,
          settings: settingsOf(chatId),
          manual,
          signal,
          onStarted: (tokens) => {
            fold.started = true;
            marked = true;
            markFold(chatId, replyId, { status: "running", tokens, at: Date.now() });
          },
        });
        if (folded === "nothing") return "nothing";
        if (folded === "failed") {
          markFold(chatId, replyId, null);
          return "failed";
        }

        host.updateSession(chatId, (s) =>
          // The conversation can have moved on while this ran; it may not have
          // gone backwards past what was just folded.
          s.messages.length >= folded.compaction.throughIndex ? { ...s, compaction: folded.compaction } : s,
        );
        markFold(chatId, replyId, { status: "done", tokens: folded.tokens, at: Date.now() });
        return "done";
      } catch (error) {
        // Nothing is lost by a fold that failed, and it will be tried again.
        logSwallow("chat", error, "fold failed, retried on a later turn");
        if (marked) markFold(chatId, replyId, null);
        return "failed";
      } finally {
        if (folds.get(chatId) === fold) folds.delete(chatId);
      }
    })();

    return fold.done;
  }

  /** Writes into one message by id, so a turn never touches another reply. */
  function updateMessage(chatId: string, messageId: string, change: (message: Message) => Message) {
    host.updateSession(chatId, (s) => {
      const index = s.messages.findIndex((message) => message.id === messageId);
      if (index === -1) return s;
      const messages = s.messages.slice();
      messages[index] = change(messages[index]);
      return { ...s, messages };
    });
  }

  /** Steps left spinning by a turn that ended without finishing them. */
  function settledSteps(steps: SearchStep[] | undefined): SearchStep[] | undefined {
    return steps
      ?.filter((step) => step.isComplete || step.type !== "loading")
      .map((step) => (step.isComplete ? step : { ...step, isComplete: true }));
  }

  /** Lays out the reply a turn writes into. A retry's messages already end with its blank reply. */
  function scaffold(
    chatId: string,
    contextMessages: Message[],
    { isRetry, isContinuation }: RunOptions,
  ): { messageId: string | null; messages: Message[] } {
    let msgs: Message[];
    let messageId: string | null = null;

    if (isContinuation || isRetry) {
      msgs = [...contextMessages];
      const lastIdx = msgs.length - 1;
      if (msgs[lastIdx]?.role === "assistant") {
        // Resuming keeps the text, but the failure or stop no longer describes it.
        const {
          failed: _failed,
          error: _error,
          errorKind: _kind,
          stopped: _stopped,
          cut: _cut,
          ending: _ending,
          interrupted: _interrupted,
          ...resumed
        } = isContinuation ? promoteShown(msgs[lastIdx]) : msgs[lastIdx];
        msgs[lastIdx] = resumed;
        messageId = resumed.id;
      } else {
        logRendererEvent("renderer.agent", "WARN", "turn target not an assistant message", { role: msgs[lastIdx]?.role ?? "missing" });
      }
    } else {
      messageId = generateId();
      msgs = [...contextMessages, { id: messageId, role: "assistant" as const, content: "", steps: [] }];
    }

    host.updateSession(chatId, (s) => ({ ...s, isGenerating: true, messages: msgs }));
    return { messageId, messages: msgs };
  }

  /** Where a continuation picks up: the reply as it stands, steps included. */
  function seedFor(contextMessages: Message[]) {
    const lastMsg = contextMessages[contextMessages.length - 1];
    if (!lastMsg || lastMsg.role !== "assistant") return null;

    return {
      content: lastMsg.content || "",
      textContent: lastMsg.textContent || "",
      steps: lastMsg.steps ? [...lastMsg.steps] : [],
      toolResults: lastMsg.toolResults ?? [],
    };
  }

  /** Prices what the turn has spent so far as its rows will be priced, and asks the budget with that counted. */
  function passBudget(model: string, stops: Map<string, BudgetStop>): AgentHost["passBudget"] {
    const { priceTurn, checkBudget } = host;
    if (!priceTurn || !checkBudget) return undefined;
    return async (sending, spent) => {
      const stop = await checkBudget(sending, await runningSpend(model, spent, priceTurn));
      const text = budgetText(stop);
      if (stop && text) stops.set(text, stop);
      return text;
    };
  }

  /** A reply that fails on a budget stop: the person's words, and its kind whatever language they are in. */
  function budgetFailure(stop: BudgetStop): Error {
    return Object.assign(new Error(budgetShown(stop.status, host.t, stop.providerLabel)), { errorKind: "budget" as const });
  }

  function abortableDelay(ms: number, signal: AbortSignal): Promise<void> {
    return new Promise((resolve, reject) => {
      const abort = () => {
        clearTimeout(timer);
        reject(Object.assign(new Error("aborted"), { name: "AbortError" }));
      };
      const timer = setTimeout(() => {
        signal.removeEventListener("abort", abort);
        resolve();
      }, ms);
      if (signal.aborted) abort();
      else signal.addEventListener("abort", abort, { once: true });
    });
  }

  /** A turn with no model never starts. Whoever set the chat's context, such as a routine, hears that it failed. */
  function endWithoutModel(chatId: string) {
    const context = chatContexts.get(chatId);
    if (!context || runs.has(chatId)) return;
    context.onEnded?.(chatId, { aborted: false, failed: true });
    host.onFinished?.(chatId, true);
  }

  async function run(
    chatId: string,
    contextMessages: Message[],
    options: RunOptions = {},
  ) {
    const context = chatContexts.get(chatId);
    const model = turnModel(chatId, options.agent);
    if (!model) {
      endWithoutModel(chatId);
      return;
    }
    const permission = permissionOf(chatId);

    runs.get(chatId)?.abort();
    const unwinding = settling.get(chatId);

    const pendingFold = folds.get(chatId);

    // A turn that rewrites history makes the notes being written wrong.
    if (pendingFold && !options.waitForFold) pendingFold.controller.abort();

    const correlationId = newCorrelationId();
    const controller = new AbortController();
    runs.set(chatId, controller);
    if (options.deviceId) turnOwner.set(chatId, options.deviceId);
    else turnOwner.delete(chatId);
    turnModels.set(chatId, [model]);
    latest.set(chatId, controller);
    notify();

    let finishSettling = () => {};
    const settled = new Promise<void>((resolve) => {
      finishSettling = resolve;
    });
    settling.set(chatId, settled);

    const laid = scaffold(chatId, contextMessages, options);
    const messageId = laid.messageId;
    if (messageId) turnMessage.set(chatId, messageId);
    else turnMessage.delete(chatId);

    // A turn that was replaced or stopped and replaced may still be unwinding; its writes are dropped.
    const live = () => latest.get(chatId) === controller;
    const patch = (change: Partial<MessageVersion>, sessionPatch?: Partial<ChatSession>) => {
      if (!live()) return;
      const reply = host.getSession(chatId)?.messages.find((message) => message.id === messageId);
      host.patchActiveMessage(chatId, reply?.stopped ? lateWrites(reply, change) : change, sessionPatch, messageId ?? undefined);
    };

    const history = modelHistory(options.isContinuation ? laid.messages : laid.messages.slice(0, -1));
    const seed = options.isContinuation ? seedFor(laid.messages) : null;
    const seedResults = laid.messages[laid.messages.length - 1]?.toolResults ?? [];
    let failed = false;
    let failedKind: string | null = null;

    const wroteAnything = () => {
      const message = host.getSession(chatId)?.messages.find((m) => m.id === messageId);
      return Boolean(
        message?.content?.trim() ||
          message?.textContent?.trim() ||
          message?.steps?.some((step) => step.type !== "loading" && step.type !== "thinking"),
      );
    };

    try {
      // The turn this one replaced lets go of the engine first, or both talk to it at once.
      if (unwinding) {
        await Promise.race([unwinding, abortableDelay(UNWIND_WAIT_MS, controller.signal)]);
        if (controller.signal.aborted) return;
      }

      // An appending turn waits for the fold: it takes seconds and shrinks the prompt. Meanwhile
      // the reply says it is compacting, not that the model is warming up.
      if (pendingFold && options.waitForFold) {
        if (pendingFold.started) {
          patch({
            steps: [
              {
                id: generateId(),
                type: "loading",
                content: host.t("compactingConversation"),
                isComplete: false,
              },
            ],
          });
        }

        await pendingFold.done;
        if (controller.signal.aborted) return;

        patch({ steps: [] });
      }

      // Retry on a reply the budget stopped is the user's "continue anyway", and holds for that one send.
      const overridden = overBudgetOk.delete(chatId);
      if (overridden) {
        logRendererEvent("chat", "INFO", "budget overridden", { chatId, model }, correlationId);
      } else {
        const stopped = host.checkBudget ? await host.checkBudget(model).catch(swallowed("chat", "an unreadable budget never blocks a send", null)) : null;
        if (controller.signal.aborted) return;
        if (stopped) throw budgetFailure(stopped);
      }
      // The loop reads each stop in English; the reply that fails on one shows the person's words for it.
      const stops = new Map<string, BudgetStop>();

      // Where commands run follows this turn's own mode, narrowed by its agent, and is known before the turn starts.
      // On a Mac a status that never comes leaves the turn without command tools, and the next turn asks again.
      const base = applyPersonaToEnvironment(context?.environment ?? host.getEnvironment(), chatPersona(chatId));
      const yolo = narrowPermission(permission.mode, options.agent?.permissions) === "auto";
      const readPlace = host.commandPlace;
      const placed = readPlace
        ? { ...base, commandSandbox: await Promise.race([readPlace(yolo), abortableDelay(PLACE_WAIT_MS, controller.signal).then(() => undefined)]) }
        : base;
      const temporary = Boolean(host.getSession(chatId)?.temporary);
      const environment = temporary ? temporaryEnvironment(placed) : placed;
      if (controller.signal.aborted) return;

      // Timed from here, so a fold the turn waited on is not counted as the turn.
      const startedAt = Date.now();
      // `after` lets `npm run logs:turn` follow a continue or retry back to the turn it came from.
      const after = options.isContinuation || options.isRetry ? lastTurn.get(chatId) : undefined;
      lastTurn.set(chatId, correlationId);
      logRendererEvent("chat", "INFO", "turn sent", { chatId, model, messages: history.length, continuation: Boolean(options.isContinuation), retry: Boolean(options.isRetry), after }, correlationId);

      host.onTurnStart?.();
      const request = {
        correlationId,
        model,
        settings: temporary ? temporarySettings(settingsOf(chatId)) : settingsOf(chatId),
        environment,
        messages: history,
        isContinuation: Boolean(options.isContinuation),
        seed,
        compaction: host.getSession(chatId)?.compaction,
        noLimits: noLimitsOf(chatId, host.getSession(chatId)).noLimits,
        sampling: samplingFor(settingsOf(chatId).samplingPresets, presetIdOf(chatId, host.getSession(chatId))),
        permission,
        agent: options.agent ?? null,
        ...(options.resumeResearchRunId ? { resumeResearchRunId: options.resumeResearchRunId } : {}),
        workspaceId: context?.workspaceId ?? host.getWorkspaceId(),
        chatId,
        contextBase:
          !options.isContinuation &&
          lastMeasurement?.chatId === chatId &&
          lastMeasurement.key === measuredFor(model, history)
            ? lastMeasurement.measurement
            : null,
        signal: controller.signal,
      };

      // A hook notice is a quiet line in the chat, like the background-task notes.
      const hookNote = (content: string) => {
        if (!live()) return false;
        host.updateSession(chatId, (s) => ({
          ...s,
          messages: [...s.messages, { id: generateId(), role: "user", content, notice: "hook_note" }],
        }));
        return true;
      };
      const workspaceId = request.workspaceId ?? "";
      const hooks = createHookRunner({
        entries: sanitizeHookEntries(request.settings.hooks),
        loadProject: () => turnProjectHooks(workspaceId, request.settings.hookTrust[workspaceId]),
        onNotice: (notice) => hookNote(hookNoticeText(notice, host.t)),
        workspaceId,
        chatId,
        cwd: request.environment.projectRoot ?? "",
        permissionMode: request.permission?.mode ?? "auto",
        signal: controller.signal,
      });

      const childCosts: Promise<TurnCost | undefined>[] = [];
      const gathered: string[] = [];
      const callbacks: AgentHost = {
        t: host.t,
        commandPlace: readPlace && (() => readPlace(yolo)),
        // A chat with a fixed mode of its own, as a routine's, keeps it; a live context follows its project.
        permissionMode: context?.permission
          ? undefined
          : () => context?.getPermission?.().mode ?? projectModes.get(workspaceId),
        sandboxSettled: host.sandboxSettled,
        setUpSandbox: host.setUpSandbox,
        rateCommand: request.settings.smartApprovals ? rateCommand : undefined,
        runHooks: hooks.runHooks,
        runLifecycleHook: hooks.runLifecycleHook,
        getPlan: () => host.getSession(chatId)?.plan ?? null,
        onPlan: (items) => {
          if (live()) host.updateSession(chatId, (session) => ({ ...session, plan: items }));
        },
        requestAnswer: (question) =>
          new Promise<UserReply | null>((resolve) => {
            if (context?.unattended) {
              resolve(null);
              return;
            }
            asking.set(question.id, { chatId, answer: resolve });
          }),
        unattended: context?.unattended,
        requestApproval: (approval) =>
          new Promise<ApprovalAnswer>((resolve) => {
            if (context?.unattended) {
              resolve("no");
              return;
            }
            waiting.set(approval.id, { chatId, answer: resolve });
            context?.onApproval?.(approval, chatId);
          }),
        // A chat with its own context never writes a grant into the workspace on screen.
        onGrant: (grant) => {
          if (!context) host.onGrant(grant);
        },
        onSteps: (steps: SearchStep[]) => patch({ steps }),
        onPatch: (change) =>
          patch(
            {
              content: change.content,
              textContent: change.textContent,
              steps: change.steps,
            },
            { updatedAt: Date.now() },
          ),
        onStartContext: (startContext) => patch({ startContext }),
        onToolResult: (result) => {
          gathered.push(result);
          patch({ toolResults: keepToolResults([...(options.isContinuation ? seedResults : []), ...gathered]) });
        },
        onOutOfContext: (outOfContext: boolean, info?: OutOfContextInfo) => {
          if (!live()) return;
          host.updateSession(chatId, (s) =>
            s.isOutOfContext === outOfContext && s.outOfContextInfo === info
              ? s
              : { ...s, isOutOfContext: outOfContext, outOfContextInfo: info },
          );
        },
        onMetrics: (metrics: TurnMetrics | null) => patch({ metrics }),
        checkBudget: host.checkBudget && (async (sending) => budgetText((await host.checkBudget?.(sending)) ?? null)),
        passBudget: overridden ? undefined : passBudget(model, stops),
        // A child on another model gets its own row: one row has one model, provider and price.
        onChildMetrics: (child) => {
          const priced = host.priceTurn ? host.priceTurn(child.model, child).catch(swallowed("chat", "the child run is kept without a price")) : Promise.resolve(undefined);
          childCosts.push(priced);
          // Its tool calls already count in the parent's row, and its time is inside the parent's task.
          void priced.then((cost) => host.recordMetrics?.({
            recordedAt: Date.now(),
            workspaceId: host.getSession(chatId)?.workspaceId ?? host.getWorkspaceId(),
            chatId: temporary ? null : chatId,
            model: child.model,
            promptTokens: child.promptTokens,
            responseTokens: child.responseTokens,
            responseMs: child.responseMs,
            firstTokenMs: child.timeToFirstTokenMs,
            loadMs: child.loadMs,
            taskMs: 0,
            loops: 0,
            tools: {},
            ...cost,
          }));
        },
        onChildRun: (child) => {
          const models = runs.get(chatId) === controller ? turnModels.get(chatId) : undefined;
          models?.push(child);
          return () => {
            const at = models?.indexOf(child) ?? -1;
            if (at !== -1) models?.splice(at, 1);
            if (!engineBusy()) dispatchWaiting();
          };
        },
        onLive: (liveTurn) => {
          if (live()) setLiveTurn(chatId, liveTurn);
        },
        takeSteering: () => {
          const notes = steers.get(chatId) ?? [];
          setSteers(chatId, []);
          return live() ? notes : [];
        },
      };

      const result = await runWithQuietRetry(() => runAgentTurn(request, callbacks), {
        signal: controller.signal,
        wroteAnything,
        showSteps: (steps) => patch({ steps }),
        text: (key) => host.t(key),
        wait: (ms) => abortableDelay(ms, controller.signal),
        onRetry: (kind, attempt) => logRendererEvent("chat", "WARN", "turn retried", { chatId, kind, attempt }, correlationId),
      });

      logRendererEvent(
        "chat",
        "INFO",
        result.aborted ? "turn stopped" : "turn finished",
        { chatId, durMs: Date.now() - startedAt, loops: result.loops, exhausted: Boolean(result.exhausted) },
        correlationId,
      );

      logRendererEvent(
        "chat",
        result.aborted ? "WARN" : "INFO",
        "turn summary",
        {
          chatId,
          model: result.metrics?.model || model,
          // Providers that report no timings leave the numbers below out; this says which case it is.
          hasMetrics: Boolean(result.metrics),
          promptTokens: result.metrics?.promptTokens,
          outputTokens: result.metrics?.responseTokens,
          ttftMs: result.metrics?.timeToFirstTokenMs,
          tokensPerSecond:
            result.metrics?.responseMs && result.metrics.responseTokens
              ? Math.round((result.metrics.responseTokens / result.metrics.responseMs) * 10000) / 10
              : undefined,
          toolCalls: Object.values(result.toolCalls ?? {}).reduce((sum: number, count) => sum + Number(count), 0),
          loops: result.loops,
          aborted: Boolean(result.aborted),
          durMs: Date.now() - startedAt,
        },
        correlationId,
      );

      // A stopped turn still spent, so it is saved for the budget; `aborted` keeps it out of the speed figures.
      if (result.metrics) {
        const priced = result.metrics.model || model;
        // A failed lookup costs the turn its price, never its row.
        const cost = host.priceTurn ? await host.priceTurn(priced, result.metrics).catch(swallowed("chat", "the turn is kept without a price")) : undefined;
        // A temporary chat leaves a row only for paid use, which the spending limit has to count, and no chat id.
        if (!temporary || isRemote(priced)) host.recordMetrics?.({
          recordedAt: Date.now(),
          workspaceId: host.getSession(chatId)?.workspaceId ?? host.getWorkspaceId(),
          chatId: temporary ? null : chatId,
          model: priced,
          promptTokens: result.metrics.promptTokens,
          responseTokens: result.metrics.responseTokens,
          responseMs: result.metrics.responseMs,
          firstTokenMs: result.metrics.timeToFirstTokenMs,
          loadMs: result.metrics.loadMs,
          taskMs: Date.now() - startedAt,
          loops: result.loops,
          tools: temporary ? {} : result.toolCalls ?? {},
          aborted: Boolean(result.aborted),
          ...cost,
        });
        // The reply shows its children's spend on other models too; only their own rows count toward Stats and the cap.
        const shown = result.aborted ? undefined : withChildCosts(cost, await Promise.all(childCosts));
        if (shown) patch({ metrics: { ...result.metrics, cost: shown } });
      }

      // The closing text can be a fallback the stream never carried, so it is written on every finish.
      if (result.exhausted || !result.aborted) {
        patch(
          {
            steps: result.steps,
            textContent: result.textContent,
            ...(result.outOfContext || result.ending === "outputLimit" || result.ending === "repeating" ? { cut: true } : {}),
            ...(result.ending ? { ending: result.ending } : {}),
            ...(result.providerState && !result.aborted ? { provider_state: result.providerState } : {}),
            // A continuation adds to the tool output the reply already carried.
            ...(result.toolResults?.length
              ? { toolResults: keepToolResults([...(options.isContinuation ? seedResults : []), ...result.toolResults]) }
              : {}),
          },
          { updatedAt: Date.now(), isOutOfContext: result.outOfContext },
        );
      }
      // The pass that crossed the limit is saved and shown above; the stop reads as the reply's failure, as before a send.
      if (result.budgetStop) {
        const stop = stops.get(result.budgetStop);
        throw Object.assign(stop ? budgetFailure(stop) : new Error(result.budgetStop), { errorKind: "budget", toolResults: result.toolResults ?? [] });
      }

      // A long task that worked may be worth keeping as a skill. The offer is a card; nothing is written until the user says so.
      if (
        live() &&
        !temporary &&
        shouldOfferSkillDraft({
          settings: request.settings,
          codeMode: Boolean(request.environment.hasFolder),
          aborted: Boolean(result.aborted),
          failed: false,
          toolCalls: result.toolCalls,
        })
      ) {
        const skillDraft = buildDraftSource(chatId, model, history, result.steps);
        host.updateSession(chatId, (s) => ({
          ...s,
          messages: [
            ...s.messages.filter((message) => message.notice !== "skill_draft"),
            { id: generateId(), role: "user", content: "", notice: "skill_draft", skillDraft },
          ],
        }));
      }
    } catch (err: unknown) {
      if (err instanceof Error && err.name !== "AbortError") {
        failed = true;
        const errorMessage = err.message || host.t("errorFallback");
        const errorKind = (err as Error & { errorKind?: TurnErrorKind }).errorKind ?? classifyTurnError(errorMessage);
        failedKind = errorKind;
        logRendererError("chat", "turn failed", err, { chatId, model, kind: errorKind, shown: "failed assistant message" }, correlationId);

        // The reason goes in `error`, never the reply: the model would read it back as its own words.
        const gathered = (err as Error & { toolResults?: string[] }).toolResults ?? [];
        const kept = keepToolResults([...(options.isContinuation ? seedResults : []), ...gathered]);
        const fail = (message: Message): Message => {
          const steps = settledSteps(message.steps);
          const next: Message = { ...message, failed: true, error: errorMessage, errorKind };
          if (kept.length > 0) next.toolResults = kept;
          if (steps && steps.length > 0) next.steps = steps;
          else delete next.steps;
          return next;
        };
        if (live() && messageId) updateMessage(chatId, messageId, fail);
      }
    } finally {
      finishSettling();
      if (settling.get(chatId) === settled) settling.delete(chatId);

      if (runs.get(chatId) === controller) {
        const previousOwner = turnOwner.get(chatId);
        turnOwner.delete(chatId);
        runs.delete(chatId);
        setLiveTurn(chatId, null);
        notify();
        if (runs.size === 0 && waitingTurn.length === 0) host.onIdle?.();

        host.updateSession(chatId, (s) =>
          s.isGenerating ? { ...s, isGenerating: false } : s,
        );
        const cutSession = !controller.signal.aborted && !failed ? host.getSession(chatId) : undefined;
        const cut = cutSession?.isOutOfContext ? cutSession.outOfContextInfo : undefined;
        const continuing = Boolean(cutSession && cut && model && !inOtherProject(cutSession) && autoContinueWindow(cut, nextContextSize(model, cut.modelMax, cut.loaded)) !== null);
        context?.onEnded?.(chatId, { aborted: controller.signal.aborted, failed, continuing });

        queueUnreadSteers(chatId);

        // The user is now reading rather than waiting, which is the only
        // moment folding is free.
        const othersWaiting = waitingTurn.length > 0;
        if (!controller.signal.aborted) {
          if (!continuing) host.onFinished?.(chatId, failed);
          // A reply the context cut resumes at the next window up, ahead of queued messages.
          if (continuing && cutSession && cut && model) {
            growWindow(chatId, model, cut);
            dismissOutOfContext(chatId);
            void run(chatId, cutSession.messages, { isContinuation: true, agent: chatAgent.get(chatId), deviceId: previousOwner });
          } else if (othersWaiting && holdsEngine([turnModel(chatId, queueOf(chatId)[0]?.agent) ?? ""])) {
            // Another chat asked first, so this chat's own queue goes behind it.
            if (!failed && queueOf(chatId).length > 0) waitForTurn(chatId);
          } else if (failed) {
            // Retry has to see the whole conversation; only a window that cannot grow is folded first, as /compact would.
            if (failedKind === "context" && (settingsOf(chatId).fixedContextSize != null || isRemote(model))) void compactChat(chatId, true);
          } else if (!dispatchNext(chatId)) {
            void compactChat(chatId, false);
            void wakeForEnded(chatId);
          }
        }
        if (!engineBusy() && othersWaiting) {
          dispatchWaiting();
          if (runs.size === 0) host.onIdle?.();
        }
      }
    }
  }

  /** Sends the first queued message, if any. */
  function dispatchNext(chatId: string): boolean {
    const session = host.getSession(chatId);
    // Sending into a deleted chat would bring it back.
    if (!session) {
      parked.delete(chatId);
      setQueue(chatId, []);
      return false;
    }
    if ((parked.has(chatId) || queueOf(chatId).length > 0) && inOtherProject(session)) {
      heldForProject.add(chatId);
      return false;
    }
    if ((parked.has(chatId) || queueOf(chatId).length > 0) && readFirst(chatId)) return true;
    const held = parked.get(chatId);
    if (held) {
      parked.delete(chatId);
      releaseParked(chatId, held.replyId, held.agent, held.deviceId);
      labelParked();
      return true;
    }
    const [next, ...rest] = queueOf(chatId);
    if (!next) return false;
    setQueue(chatId, rest);
    send(chatId, next.content, next.attachments, next.typedText, next.agent, next.deviceId);
    return true;
  }

  function waitForTurn(chatId: string) {
    if (!waitingTurn.includes(chatId)) waitingTurn.push(chatId);
    labelParked();
  }

  /** Rewrites each waiting reply with its place in line, which moves as the chats ahead of it go. */
  function labelParked() {
    for (const [index, chatId] of waitingTurn.entries()) {
      const held = parked.get(chatId);
      if (!held) continue;
      const content = host
        .t("messageQueued")
        .replace("{position}", String(index + 1))
        .replace("{total}", String(waitingTurn.length));
      host.updateSession(chatId, (s) => ({
        ...s,
        messages: s.messages.map((message) =>
          message.id === held.replyId
            ? { ...message, steps: [{ id: held.stepId, type: "loading" as const, content, isComplete: false }] }
            : message,
        ),
      }));
    }
  }

  /** Stopping a waiting chat leaves its message sent and its reply stopped, as a stopped turn does. */
  function cancelParked(chatId: string) {
    const held = parked.get(chatId);
    if (!held) return;
    parked.delete(chatId);
    const place = waitingTurn.indexOf(chatId);
    if (place !== -1) waitingTurn.splice(place, 1);
    host.updateSession(chatId, (s) => ({
      ...s,
      messages: s.messages.map((message) =>
        message.id === held.replyId ? { ...message, stopped: true, steps: [] } : message,
      ),
    }));
    labelParked();
  }

  /** The chat's turn at last: the waiting reply goes and the stored message runs as a normal turn. */
  function releaseParked(chatId: string, replyId: string, agent?: AgentTurn, deviceId?: string) {
    const session = host.getSession(chatId);
    const messages = (session?.messages ?? []).filter((message) => message.id !== replyId);
    if (!chatContexts.get(chatId)?.model && !host.getModel()) {
      host.updateSession(chatId, (s) => ({ ...s, messages, isGenerating: false }));
      endWithoutModel(chatId);
      return;
    }
    host.updateSession(chatId, (s) => ({ ...s, messages }));
    chatAgent.set(chatId, agent);
    void run(chatId, messages, { waitForFold: true, agent, deviceId });
  }

  /** Hands the model to the chat that has waited longest and still has something queued. */
  function dispatchWaiting() {
    while (waitingTurn.length > 0 && !engineBusy()) dispatchNext(waitingTurn.shift()!);
  }

  /** A new message from the user. While another chat's turn runs it waits in this chat's queue, or `ahead` of it. */
  function send(chatId: string, content: string, attachments?: Attachment[], typedText?: string, agent?: AgentTurn, deviceId?: string, ahead = false) {
    wakes.delete(chatId);
    stoppedByUser.delete(chatId);
    if (host.oneTurnAtATime && holdsEngine([turnModel(chatId, agent) ?? ""]) && engineBusy() && !runs.has(chatId)) {
      const queue = queueOf(chatId);
      if (parked.has(chatId) || (queue.length > 0 && !ahead)) {
        const item = { id: generateId(), content, attachments, typedText, agent, ...(deviceId ? { deviceId } : {}) };
        setQueue(chatId, ahead ? [item, ...queue] : [...queue, item]);
        waitForTurn(chatId);
      } else {
        park(chatId, content, attachments, typedText, agent, deviceId);
      }
      return;
    }
    deliver(chatId, content, attachments, undefined, typedText, agent, undefined, deviceId);
  }

  /** A background task ended while nobody was looking: tell the model, in a turn of its own. The
   * report is taken from the main process only once the turn is certain to start, so nothing is lost. */
  async function wakeForEnded(chatId: string) {
    const tasks = typeof window === "undefined" ? undefined : window.draggy?.tasks;
    const session = host.getSession(chatId);
    if (!tasks || !session) return;
    if (inOtherProject(session)) {
      heldForProject.add(chatId);
      return;
    }
    if (runs.has(chatId) || parked.has(chatId) || folds.has(chatId) || queueOf(chatId).length > 0) return;
    if (stoppedByUser.has(chatId) || (wakes.get(chatId) ?? 0) >= MAX_CONSECUTIVE_WAKES) return;
    if (readFirst(chatId)) return;

    const taken = await tasks.takeInbox(chatId).catch(swallowed("tasks", "the report stays queued for the next turn", null));
    if (!taken?.items || taken.items.length === 0) return;
    const note = describeEnded(taken.items, host.t);

    // A turn began while the report was on its way: it reads the report as a note instead.
    if (runs.has(chatId) || host.oneTurnAtATime && holdsEngine([turnModel(chatId) ?? ""]) && engineBusy()) {
      setSteers(chatId, [...(steers.get(chatId) ?? []), note]);
      return;
    }
    wakes.set(chatId, (wakes.get(chatId) ?? 0) + 1);
    deliver(chatId, note, undefined, "tasks_ended");
  }

  // The skill card reports that it is done (saved, discarded or dismissed), and the offer leaves the chat.
  if (typeof window !== "undefined") {
    window.addEventListener(SKILL_DRAFT_DONE_EVENT, (event) => {
      const { chatId, messageId } = (event as CustomEvent<{ chatId: string; messageId: string }>).detail;
      host.updateSession(chatId, (s) => ({ ...s, messages: s.messages.filter((message) => message.id !== messageId) }));
    });
  }

  if (typeof window !== "undefined") {
    window.draggy?.tasks?.onEvent?.((event) => {
      if (event.type === "ended" && event.wake) void wakeForEnded(event.chatId);
    });
  }

  /** Puts the message in its chat at once, with a reply saying it waits, so the chat exists meanwhile. */
  function park(chatId: string, content: string, attachments?: Attachment[], typedText?: string, agent?: AgentTurn, deviceId?: string) {
    const existing = host.getSession(chatId);
    const userMessage: Message = { id: generateId(), role: "user", content, attachments, ...(typedText ? { typedText } : {}) };
    const held = { replyId: generateId(), stepId: generateId(), agent, deviceId };
    const reply: Message = { id: held.replyId, role: "assistant", content: "", steps: [] };
    parked.set(chatId, held);

    if (existing) {
      host.updateSession(chatId, (s) => ({
        ...s,
        isGenerating: true,
        updatedAt: Date.now(),
        messages: [...s.messages, userMessage, reply],
      }));
    } else {
      host.addSession({
        id: chatId,
        workspaceId: chatContexts.get(chatId)?.workspaceId ?? host.getWorkspaceId(),
        title: content.trim()
          ? titleFromContent(typedText ?? content, host.t("newDiscussion"))
          : attachments && attachments.length > 0
            ? host.t("attachedFiles")
            : host.t("newDiscussion"),
        messages: [userMessage, reply],
        updatedAt: Date.now(),
        isGenerating: true,
      });
    }
    waitForTurn(chatId);
  }

  /** Starts the turn, and the conversation if this is its first message. */
  function deliver(
    chatId: string,
    content: string,
    attachments?: Attachment[],
    notice?: Message["notice"],
    typedText?: string,
    agent?: AgentTurn,
    resumeResearchRunId?: string,
    deviceId?: string,
  ) {
    chatAgent.set(chatId, agent);
    const existing = host.getSession(chatId);

    const userMessage: Message = {
      id: generateId(),
      role: "user",
      content,
      attachments,
      ...(notice ? { notice } : {}),
      ...(typedText ? { typedText } : {}),
    };

    if (!existing) {
      host.addSession({
        id: chatId,
        workspaceId: chatContexts.get(chatId)?.workspaceId ?? host.getWorkspaceId(),
        title: content.trim()
          ? titleFromContent(typedText ?? content, host.t("newDiscussion"))
          : attachments && attachments.length > 0
            ? host.t("attachedFiles")
            : host.t("newDiscussion"),
        messages: [],
        updatedAt: Date.now(),
        isGenerating: false,
      });
    }

    void run(chatId, [...(existing?.messages || []), userMessage], {
      waitForFold: true,
      agent,
      resumeResearchRunId,
      deviceId,
    });
  }

  function resumeResearch(chatId: string, runId: string, content: string) {
    if (runs.has(chatId) || parked.has(chatId)) return;
    wakes.delete(chatId);
    stoppedByUser.delete(chatId);
    deliver(chatId, content, undefined, undefined, undefined, undefined, runId);
  }

  /** Every change to the notes goes through here so the transcript can show them while they wait. */
  function setSteers(chatId: string, notes: string[]) {
    if (notes.length === 0) {
      if (!steers.delete(chatId)) return;
    } else {
      steers.set(chatId, notes);
    }
    steerSnapshot = Object.fromEntries(steers);
    for (const listener of [...steerListeners]) listener();
  }

  /** Notes the turn ended before reading wait at the front of the queue. */
  function queueUnreadSteers(chatId: string) {
    const unread = steers.get(chatId);
    if (!unread) return;
    setSteers(chatId, []);
    setQueue(chatId, [...unread.map((content) => ({ id: generateId(), content })), ...queueOf(chatId)]);
  }

  function queueOf(chatId: string): QueuedMessage[] {
    return queueMap.get(chatId) ?? [];
  }

  function setQueue(chatId: string, queue: QueuedMessage[]) {
    if (queue.length === 0) queueMap.delete(chatId);
    else queueMap.set(chatId, queue);
    saveQueue(chatId, host.getSession(chatId)?.temporary ? [] : queue);
    publishQueues();
  }

  function publishQueues() {
    queueSnapshot = Object.fromEntries(queueMap);
    for (const listener of [...queueListeners]) listener();
  }

  function clearIdleWait(chatId: string) {
    if (queueOf(chatId).length > 0 || parked.has(chatId)) return;
    if (!turnOwner.has(chatId)) chatContexts.get(chatId)?.onQueueCleared?.(chatId);
    if (runs.has(chatId)) return;
    const place = waitingTurn.indexOf(chatId);
    if (place !== -1) waitingTurn.splice(place, 1);
  }

  function enqueue(chatId: string, content: string, attachments?: Attachment[], typedText?: string, agent?: AgentTurn, deviceId?: string) {
    if (!content.trim() && !(attachments && attachments.length > 0)) return;
    if (!runs.has(chatId)) {
      send(chatId, content, attachments, typedText, agent, deviceId);
      return;
    }
    setQueue(chatId, [...queueOf(chatId), { id: generateId(), content, attachments, typedText, agent, ...(deviceId ? { deviceId } : {}) }]);
  }

  /** The new wording may be another command, or none, so the typed line and the agent change with it. */
  function editQueued(chatId: string, id: string, content: string, typedText?: string, agent?: AgentTurn) {
    setQueue(chatId, queueOf(chatId).map((item) => (item.id === id ? { ...item, content, typedText, agent } : item)));
  }

  function removeQueued(chatId: string, id: string) {
    const before = queueOf(chatId);
    const kept = before.filter((item) => item.id !== id);
    if (kept.length === before.length) return;
    setQueue(chatId, kept);
    clearIdleWait(chatId);
  }

  function restoreQueued(chatId: string, items: QueuedMessage[]) {
    if (!host.getSession(chatId)) return;
    if (items.some((item) => item.filesUnread)) {
      void filesRead.then((files) => restoreQueued(chatId, withFiles(items, files)));
      return;
    }
    const queue = queueOf(chatId);
    const held = new Set(queue.map((item) => item.id));
    // A device unpaired since the messages were cleared does not get its own back.
    const revoked = ({ deviceId }: QueuedMessage) => Boolean(deviceId && pairedDevices && !pairedDevices.includes(deviceId));
    const back = items.filter((item) => !held.has(item.id) && !revoked(item));
    if (back.length > 0) setQueue(chatId, [...back, ...queue]);
  }

  function moveQueued(chatId: string, id: string, offset: number) {
    const queue = queueOf(chatId).slice();
    const from = queue.findIndex((item) => item.id === id);
    const to = from + offset;
    if (from === -1 || to < 0 || to >= queue.length) return;
    const [item] = queue.splice(from, 1);
    queue.splice(to, 0, item);
    setQueue(chatId, queue);
  }

  /** Takes the running turn's place, and the engine with it: chats waiting in line go on waiting. */
  function sendNow(chatId: string, content: string, attachments?: Attachment[], typedText?: string, agent?: AgentTurn, deviceId?: string) {
    const stopped = runs.has(chatId) && halt(chatId);
    send(chatId, content, attachments, typedText, agent, deviceId, true);
    // The new turn may run in the cloud, or not start at all, and then the engine is free.
    if (stopped) releaseEngine();
  }

  // Sent now as it would be after the turn: with what the user typed and the agent it was queued for.
  function sendQueuedNow(chatId: string, id: string) {
    const item = queueOf(chatId).find((queued) => queued.id === id);
    if (!item) return;
    if (item.filesUnread) {
      void filesRead.then(() => sendQueuedNow(chatId, id));
      return;
    }
    removeQueued(chatId, id);
    sendNow(chatId, item.content, item.attachments, item.typedText, item.agent, item.deviceId);
  }

  function keepDevices(paired: string[]) {
    pairedDevices = paired;
    const revoked = (deviceId?: string) => deviceId !== undefined && !paired.includes(deviceId);
    for (const [chatId, queue] of [...queueMap]) {
      const kept = queue.filter((item) => !revoked(item.deviceId));
      if (kept.length === queue.length) continue;
      setQueue(chatId, kept);
      clearIdleWait(chatId);
    }
    for (const [chatId, held] of [...parked]) {
      if (!revoked(held.deviceId)) continue;
      stop(chatId);
      // Keep waiting turns for other devices queued in the same chat alive.
      if (queueOf(chatId).length > 0) waitForTurn(chatId);
    }
    for (const [chatId, owner] of [...turnOwner]) {
      if (revoked(owner) && runs.has(chatId)) stop(chatId);
    }
  }

  function steer(chatId: string, content: string) {
    if (!content.trim()) return;
    if (!runs.has(chatId) || !turnMessage.has(chatId)) {
      enqueue(chatId, content);
      return;
    }
    setSteers(chatId, [...(steers.get(chatId) ?? []), content]);
    logRendererEvent("chat", "INFO", "turn steered", { chatId, chars: content.length });
  }

  function unsteer(chatId: string, index: number): boolean {
    const notes = steers.get(chatId) ?? [];
    if (index < 0 || index >= notes.length) return false;
    setSteers(chatId, notes.filter((_, at) => at !== index));
    return true;
  }

  function regenerate(chatId: string, index?: number, deviceId?: string) {
    const session = host.getSession(chatId);
    if (!session) return;

    const last = session.messages[typeof index === "number" ? index : session.messages.length - 1];
    if (last?.failed && last.errorKind === "budget") overBudgetOk.add(chatId);
    const at = typeof index === "number" && index >= 0 ? index : session.messages.length - 1;
    // A fold never reaches the last reply, so retrying it waits for the fold rather than cancelling it.
    const waitForFold = at === session.messages.length - 1;
    const before = session.messages.slice(0, at);

    // A failed reply keeps what it produced and resumes from there, so Retry never throws work away.
    const failedIdx = typeof index === "number" ? index : session.messages.length - 1;
    const failed = session.messages[failedIdx];
    // Tool output counts too: a tool that showed no row leaves nothing else, and starting over would run it again.
    const partial = failed
      ? Boolean(failed.textContent?.trim() || failed.steps?.length || (failed.content && failed.content !== failed.error) || failed.toolResults?.length)
      : false;
    // Every failed reply, a context one too, carries on in place with its steps and tool output kept.
    if (failed?.failed && failed.error && partial && failedIdx === session.messages.length - 1) {
      const resumed = { ...failed };
      if (resumed.content === resumed.error) resumed.content = "";
      delete resumed.failed;
      delete resumed.error;
      const messages = [...session.messages.slice(0, failedIdx), resumed];
      host.updateSession(chatId, (s) => ({ ...s, messages }));
      void run(chatId, messages, { isContinuation: true, waitForFold, agent: chatAgent.get(chatId), deviceId });
      return;
    }

    // A question that never got its reply is simply asked again.
    if (at === session.messages.length - 1 && session.messages[at]?.role === "user") {
      void run(chatId, session.messages, { agent: chatAgent.get(chatId), deviceId });
      return;
    }

    const next = retryAt(session.messages, at);
    if (!next) {
      logRendererEvent("renderer.agent", "WARN", "retry target not an assistant message", { index: at, role: session.messages[at]?.role ?? "missing" });
      return;
    }

    // Regenerating inside the folded range rewrites history the notes claim
    // to describe, so they have to go.
    const survived = compactionSurvives(
      session.compaction,
      before,
      typeof index === "number" ? index : undefined,
    );
    if (survived !== session.compaction) {
      host.updateSession(chatId, (s) => ({ ...s, compaction: survived }));
    }

    void run(chatId, next, { isRetry: true, waitForFold, agent: chatAgent.get(chatId), deviceId });
  }

  function editMessage(chatId: string, messageIndex: number, content: string, deviceId?: string): boolean {
    const session = host.getSession(chatId);
    // Saving an edit rewinds the files first, so like a rewind it waits for the turn to end.
    if (!session || runs.has(chatId) || parked.has(chatId)) return false;

    const msgs = editAt(session.messages, messageIndex, content);
    if (!msgs) {
      logRendererEvent("renderer.agent", "WARN", "edit target not a user message", { index: messageIndex, role: session.messages[messageIndex]?.role ?? "missing" });
      return false;
    }

    host.updateSession(chatId, (s) => ({
      ...s,
      messages: msgs,
      compaction: compactionSurvives(s.compaction, msgs, messageIndex),
    }));

    void run(chatId, msgs, { agent: chatAgent.get(chatId), deviceId });
    return true;
  }

  function rewindTo(chatId: string, messageIndex: number): boolean {
    const session = host.getSession(chatId);
    if (!session || runs.has(chatId) || parked.has(chatId)) return false;
    const msgs = rewindCut(session.messages, messageIndex);
    if (!msgs) return false;
    host.updateSession(chatId, (s) => ({
      ...s,
      messages: msgs,
      compaction: compactionSurvives(s.compaction, msgs, messageIndex + 1),
    }));
    return true;
  }

  function switchVersion(
    chatId: string,
    messageIndex: number,
    versionIndex: number,
  ) {
    // Swapping an earlier branch would take the reply being written off screen mid-turn.
    const session = host.getSession(chatId);
    if (runs.has(chatId) && session && messageIndex < session.messages.length - 1) {
      logRendererEvent("renderer.agent", "WARN", "version switch refused during a turn", { index: messageIndex });
      return;
    }

    host.updateSession(chatId, (s) => {
      const msgs = switchAt(s.messages, messageIndex, versionIndex);
      if (msgs === s.messages) return s;
      return { ...s, messages: msgs, compaction: compactionSurvives(s.compaction, msgs, messageIndex) };
    });
  }

  /** Raises the window the next load uses, so the cut reply is not cut again at the same size. */
  function growWindow(chatId: string, model: string, cut: OutOfContextInfo) {
    const grown = growContext(model, cut.modelMax, cut.loaded);
    logRendererEvent("chat", "INFO", "context grown to continue", { chatId, from: cut.loaded, to: grown, max: cut.modelMax });
  }

  function dismissOutOfContext(chatId: string) {
    host.updateSession(chatId, (s) => ({ ...s, isOutOfContext: false, outOfContextInfo: undefined }));
  }

  function continueGeneration(chatId: string, deviceId?: string) {
    const session = host.getSession(chatId);
    if (!session) return;

    // The same window would cut the reply again, so the next load goes one size up.
    const cut = session.outOfContextInfo;
    const model = host.getModel();
    if (cut?.canGrow && model) growWindow(chatId, model, cut);
    dismissOutOfContext(chatId);
    void run(chatId, session.messages, { isContinuation: true, agent: chatAgent.get(chatId), deviceId });
  }

  async function measure(
    chatId: string,
    draft: string,
    attachments: Attachment[],
    options: { signal: AbortSignal; allowLoad: boolean },
  ): Promise<ContextMeasurement | null> {
    const model = host.getModel();
    const session = host.getSession(chatId);
    if (!model || runs.has(chatId)) return null;

    const messages: Message[] = modelHistory(session?.messages ?? []);
    if (draft.trim() || attachments.length > 0) {
      messages.push({ id: DRAFT_ID, role: "user", content: draft, attachments });
    }

    const measurement = await measureTurn(
      {
        model,
        settings: session?.temporary ? temporarySettings(settingsOf(chatId)) : settingsOf(chatId),
        environment: session?.temporary
          ? temporaryEnvironment(applyPersonaToEnvironment(host.getEnvironment(), chatPersona(chatId)))
          : applyPersonaToEnvironment(host.getEnvironment(), chatPersona(chatId)),
        messages,
        compaction: session?.compaction,
        workspaceId: session?.workspaceId ?? host.getWorkspaceId(),
        noLimits: noLimitsOf(chatId, session).noLimits,
      },
      options,
    );

    if (measurement) lastMeasurement = { chatId, key: measuredFor(model, messages), measurement };
    return measurement;
  }

  function stop(chatId: string) {
    if (halt(chatId)) releaseEngine();
  }

  /** Lets the chat that has waited longest run, unless a turn still holds the engine. */
  function releaseEngine() {
    if (!engineBusy()) dispatchWaiting();
    if (runs.size === 0) host.onIdle?.();
  }

  /** Stops a chat without handing on the engine it held. True when a turn was running. */
  function halt(chatId: string): boolean {
    stoppedByUser.add(chatId);
    reading.delete(chatId);
    // A turn parked on a question cannot notice the abort until the question is
    // answered, so stopping answers it.
    refuseWaiting(chatId);
    queueUnreadSteers(chatId);
    const wasParked = parked.has(chatId);
    cancelParked(chatId);

    const controller = runs.get(chatId);
    // The run's own ending is skipped once it leaves `runs`, so the context hears it here.
    if (controller || wasParked) chatContexts.get(chatId)?.onEnded?.(chatId, { aborted: true, failed: false });
    if (controller) {
      turnOwner.delete(chatId);
      controller.abort();
      runs.delete(chatId);
      setLiveTurn(chatId, null);
      notify();

      // What it wrote stays, marked as stopped, so it can be carried on.
      const messageId = turnMessage.get(chatId);
      if (messageId) updateMessage(chatId, messageId, stopReply);
    }

    folds.get(chatId)?.controller.abort();
    folds.delete(chatId);
    heldForProject.delete(chatId);

    host.updateSession(chatId, (s) => ({ ...s, isGenerating: false }));
    return Boolean(controller);
  }

  function forget(chatId: string) {
    stop(chatId);
    turnOwner.delete(chatId);
    const place = waitingTurn.indexOf(chatId);
    if (place !== -1) waitingTurn.splice(place, 1);
    setQueue(chatId, []);
  }

  function stopAll() {
    reading.clear();
    for (const chatId of runs.keys()) refuseWaiting(chatId);
    for (const controller of runs.values()) controller.abort();
    for (const chatId of runs.keys()) setLiveTurn(chatId, null);
    const hadRuns = runs.size > 0;
    turnOwner.clear();
    runs.clear();
    if (hadRuns) host.onIdle?.();
    for (const fold of folds.values()) fold.controller.abort();
    folds.clear();
    notify();
  }

  return {
    configure: (next: TaskHost) => {
      host = next;
      const all = host.getProjectModes?.();
      if (all) for (const [id, mode] of Object.entries(all)) projectModes.set(id, mode);
      projectModes.set(host.getWorkspaceId(), host.getPermission().mode);
      if (heldForProject.size > 0) resumeHeld();
    },
    setProjectMode: (workspaceId: string, mode: PermissionMode) => {
      projectModes.set(workspaceId, mode);
    },
    run,
    send,
    regenerate,
    editMessage,
    switchVersion,
    rewindTo,
    continueGeneration,
    dismissOutOfContext,
    setChatContext,
    turnBaseOf: (chatId) => turnBase(host, chatId, chatContexts.get(chatId)),
    answerApproval,
    answerQuestion,
    compact: (chatId: string) => compactChat(chatId, true),
    measure,
    stop,
    forget,
    stopAll,
    enqueue,
    editQueued,
    removeQueued,
    restoreQueued,
    moveQueued,
    sendQueuedNow,
    keepDevices,
    steer,
    unsteer,
    sendNow,
    resumeResearch,
    pendingSteers: () => steerSnapshot,
    subscribeSteers: (listener: () => void) => {
      steerListeners.add(listener);
      return () => {
        steerListeners.delete(listener);
      };
    },
    queues: () => queueSnapshot,
    subscribeQueues: (listener: () => void) => {
      queueListeners.add(listener);
      return () => {
        queueListeners.delete(listener);
      };
    },
    isRunning: (chatId: string) => runs.has(chatId),
    running,
    subscribe: (listener: (ids: string[]) => void) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}

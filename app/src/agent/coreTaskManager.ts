import { growContext, nextContextSize } from "../llama";
import viewStrings from "../../../shared/strings/view.json";
import { titleFromContent } from "../utils";
import { logRendererEvent, logSwallow, newCorrelationId, swallowed } from "../logger";
import { measureTurn } from "./agentLoop";
import type { ContextMeasurement } from "./agentLoop";
import { answerSandbox, approvedPlan } from "./coreBridge";
import { watchCoreCommands } from "./coreCommands";
import type { CoreAgentEvent } from "./coreBridge";
import { turnSetup } from "./coreSetup";
import type { CoreChatContext, CoreFoldStart, CoreHostView, CoreSetupRequest, CoreTaskCommand, CoreTaskSnapshot, CoreTasksEvent } from "./coreTasks";
import { setLiveTurn } from "./liveTurn";
import { createReplyReader } from "./replyDelta";
import { SKILL_DRAFT_DONE_EVENT } from "./skillDraft";
import { clearRemoteSubagents, syncRemoteSubagent } from "./subagentStop";
import { settingsForChat, summarizeFold, turnBase } from "./taskManager";
import type { ChatContext, CompactOutcome, TaskHost, TaskManager } from "./taskManager";
import { DRAFT_ID, modelHistory } from "./turnHistory";
import { readFiles, withFiles } from "./queuedFiles";
import { loadQueues } from "./turnQueue";
import type { ResearchPlan } from "../research/run";
import type { Attachment, ChatStateEvent, Message, QueuedMessage } from "../types";
import type { CommandSandbox } from "../tools/registry";
import { noLimitsOf } from "../noLimits/chatFlag";
import { applyPersona, applyPersonaToEnvironment, personaOf } from "../chat/personas";
import { temporaryEnvironment, temporarySettings } from "../chat/temporaryChat";
import { presetIdOf, samplingFor } from "../ai/sampling";

/** How long a turn waits to learn where commands run before it goes on without them, as in `createTaskManager`. */
const PLACE_WAIT_MS = 5000;
/** Set once the queues the web runtime kept in this browser were handed to Rust. */
const QUEUES_IMPORTED_KEY = "draggy_core_queues_imported";
/** The words Rust writes into a chat itself, sent with the view in the user's language. */
/** The words Rust writes into a chat, which it reads from the view: one list both sides read. */
const VIEW_STRINGS = viewStrings.keys;

/** What the session store does with what Rust wrote, without saving it again. */
export interface CoreSessionWriter {
  applyStored: (event: ChatStateEvent) => void;
  applyTurnPatch: (event: CoreAgentEvent) => void;
  /** A chat Rust could not save, said once like any other failed save. */
  onSaveFailed: (reason: string) => void;
  /** A chat Rust could not read, so it did nothing in it. */
  onNotRead: (reason: string) => void;
}

const measuredFor = (model: string, messages: Message[]) => {
  const last = messages[messages.length - 1];
  const files = (last?.attachments ?? []).map((file) => `${file.name}:${file.content.length}`);
  return [model, messages.length, last?.role ?? "", last?.content ?? "", ...files].join("\n");
};

/** The "core" runtime's task manager: calls go to Rust's, and Rust's writes reach the store unsaved. The window
 * still builds turn setups, prices turns and writes fold summaries when Rust asks. */
export function createCoreTaskManager(initialHost: TaskHost, sessions: CoreSessionWriter): TaskManager {
  let host = initialHost;
  const api = window.draggy!.agent!;
  let lastMeasurement: { chatId: string; key: string; measurement: ContextMeasurement } | null = null;
  const contexts = new Map<string, ChatContext>();
  /** Requests of Rust's still being worked on, so a cancel stops them. */
  const asked = new Map<string, AbortController>();
  /** Research plans waiting for the user, answered as a plan rather than a reply. */
  const drafted = new Map<string, ResearchPlan>();
  /** The mode and place each chat's last turn started with, which its commands are placed by, as on "web". */
  const turnPlaces = new Map<string, { yolo: boolean; place: CommandSandbox | undefined }>();
  /** Cards of children that still take input, by the run that opened them. */
  const opened = new Map<string, Set<string>>();
  /** Manual folds waiting to hear how they went, by chat. */
  const folding = new Map<string, ((outcome: CompactOutcome) => void)[]>();
  let sentView = "";

  let running: string[] = [];
  let queues: Record<string, QueuedMessage[]> = {};
  let steers: Record<string, string[]> = {};
  const listeners = new Set<(ids: string[]) => void>();
  const queueListeners = new Set<() => void>();
  const steerListeners = new Set<() => void>();
  const setRunning = (next: string[]) => {
    running = next;
    for (const listener of [...listeners]) listener(running);
  };
  const setQueue = (chatId: string, queue: QueuedMessage[]) => {
    const next = { ...queues };
    if (queue.length > 0) next[chatId] = queue;
    else delete next[chatId];
    queues = next;
    for (const listener of [...queueListeners]) listener();
  };
  const setSteers = (chatId: string, notes: string[]) => {
    const next = { ...steers };
    if (notes.length > 0) next[chatId] = notes;
    else delete next[chatId];
    steers = next;
    for (const listener of [...steerListeners]) listener();
  };

  const call = (command: CoreTaskCommand): Promise<unknown> =>
    inChatOrder("chatId" in command ? command.chatId : "", () => api.task(command)).then((answer) => {
      if (!answer.success) logRendererEvent("chat", "WARN", "task refused", { type: command.type, reason: answer.error ?? "" });
      if (answer.notRead) sessions.onNotRead(answer.error ?? "");
      return answer.value;
    });
  const send = (command: CoreTaskCommand) => void call(command).catch(swallowed("chat", "the main process already logged this call"));

  const titleFor = (content: string, attachments?: Attachment[], typedText?: string) =>
    content.trim()
      ? titleFromContent(typedText ?? content, host.t("newDiscussion"))
      : attachments && attachments.length > 0
        ? host.t("attachedFiles")
        : host.t("newDiscussion");

  function configure(next: TaskHost) {
    host = next;
    const view: CoreHostView = {
      // No model at all is null, never an empty name.
      model: next.getModel() || null,
      planModel: next.getRoleModel?.("plan") || null,
      workspaceId: next.getWorkspaceId(),
      permissionMode: next.getPermission().mode,
      projectModes: next.getProjectModes?.(),
      cloudModels: [...(next.listCloud?.() ?? [])],
      oneTurnAtATime: Boolean(next.oneTurnAtATime),
      fixedContext: next.getSettings().fixedContextSize != null,
      strings: Object.fromEntries(VIEW_STRINGS.map((key) => [key, next.t(key)])),
      budgets: next.getSettings().budgets ?? null,
    };
    const key = JSON.stringify(view);
    if (key === sentView) return;
    sentView = key;
    send({ type: "configure", view });
  }

  const chatPersona = (chatId: string) => personaOf(contexts.get(chatId)?.settings ?? host.getSettings(), chatId, host.getSession(chatId));
  /** The setup a turn asks for: what `createTaskManager` reads from the host as a turn starts. */
  async function setup(request: CoreSetupRequest, signal: AbortSignal) {
    const { chatId, model } = request;
    const context = contexts.get(chatId);
    // A reload lost the chat's own permission and environment; running on the screen's could widen what it may do.
    if (request.hasContext && !context) throw new Error(host.t("chatContextLost"));
    const permission = context?.permission ?? context?.getPermission?.() ?? host.getPermission();
    // A continuation after a cut loads the next window size up.
    if (request.growFrom) growContext(model, request.growFrom.modelMax, request.growFrom.loaded);
    const temporary = Boolean(host.getSession(chatId)?.temporary);
    const persona = chatPersona(chatId);
    const placed = applyPersonaToEnvironment(context?.environment ?? host.getEnvironment(), persona);
    const base = temporary ? temporaryEnvironment(placed) : placed;
    // A file-defined agent never runs here yet, so the turn keeps the chat's own mode.
    const yolo = permission.mode === "auto";
    const place = host.commandPlace
      ? await Promise.race([
          host.commandPlace(yolo),
          new Promise<undefined>((resolve) => {
            const timer = setTimeout(resolve, PLACE_WAIT_MS);
            signal.addEventListener("abort", () => (clearTimeout(timer), resolve(undefined)), { once: true });
          }),
        ])
      : undefined;
    const environment = host.commandPlace ? { ...base, commandSandbox: place } : base;
    turnPlaces.set(chatId, { yolo, place: environment.commandSandbox });
    host.onTurnStart?.();
    return turnSetup({
      model,
      settings: temporary ? temporarySettings(applyPersona(settingsForChat(host, chatId, context), persona)) : applyPersona(settingsForChat(host, chatId, context), persona),
      environment,
      permission,
      workspaceId: context?.workspaceId ?? host.getWorkspaceId(),
      correlationId: newCorrelationId(),
      contextBase:
        !request.isContinuation && lastMeasurement?.chatId === chatId && lastMeasurement.key === request.measuredKey ? lastMeasurement.measurement : null,
      unattended: Boolean(context?.unattended),
      noLimits: noLimitsOf(chatId, host.getSession(chatId)).noLimits,
      sampling: samplingFor((context?.settings ?? host.getSettings()).samplingPresets, presetIdOf(chatId, host.getSession(chatId))),
      t: host.t,
    });
  }

  /** The window's half of a fold Rust asked for. Null when there was nothing to fold. */
  async function fold(chatId: string, manual: boolean, signal: AbortSignal) {
    const active = host.getModel();
    let session = host.getSession(chatId);
    if (session?.unloaded && host.loadChat) {
      session = await host.loadChat(chatId);
      if (!session) throw new Error("fold failed");
    }
    if (!active || !session) return null;
    const folded = await summarizeFold({
      session,
      active,
      model: host.getRoleModel?.("summary") || active,
      settings: applyPersona(host.getSettings(), chatPersona(chatId)),
      manual,
      signal,
      onStarted: (tokens) => send({ type: "foldStarted", chatId, tokens }),
    });
    if (folded === "failed") throw new Error("fold failed");
    return folded === "nothing" ? null : folded;
  }

  function answer(requestId: string, work: (signal: AbortSignal) => Promise<unknown>) {
    const controller = new AbortController();
    asked.set(requestId, controller);
    void work(controller.signal)
      .then(
        (value) => api.hostReply({ requestId, value: value ?? null }),
        (error: unknown) => api.hostReply({ requestId, error: error instanceof Error ? error.message : String(error) }),
      )
      .catch(swallowed("chat", "a request Rust gave up on needs no answer"))
      .finally(() => asked.delete(requestId));
  }

  function onTasks(event: CoreTasksEvent) {
    switch (event.type) {
      case "running":
        setRunning(event.chats);
        return;
      case "ended": {
        contexts.get(event.chatId)?.onEnded?.(event.chatId, { aborted: event.aborted, failed: event.failed, continuing: event.continuing });
        if (!event.aborted && !event.continuing) host.onFinished?.(event.chatId, event.failed);
        if (event.idle) host.onIdle?.();
        return;
      }
      case "saveFailed":
        sessions.onSaveFailed(event.reason);
        return;
      case "folded": {
        const waiting = folding.get(event.chatId) ?? [];
        folding.delete(event.chatId);
        for (const resolve of waiting) resolve(event.outcome);
        return;
      }
      case "setupRequest":
        answer(event.requestId, (signal) => setup(event, signal));
        return;
      case "windowRequest":
        answer(event.requestId, async () => nextContextSize(event.model, event.cut.modelMax, event.cut.loaded));
        return;
      case "foldRequest":
        answer(event.requestId, (signal) => fold(event.chatId, event.manual, signal));
        return;
      case "cancel":
        asked.get(event.requestId)?.abort();
        return;
    }
  }

  const replies = createReplyReader((runId) =>
    call({ type: "resend", runId }).catch(swallowed("chat", "the next delta that does not fit asks again")),
  );

  function onEvent(sentEvent: CoreAgentEvent) {
    const event = replies.read(sentEvent);
    if (!event) return;
    const sent = swallowed("agent", "an answer to a turn that ended is dropped");
    const context = contexts.get(event.chatId);
    if (event.revision !== undefined) {
      sessions.applyTurnPatch(event);
      return;
    }
    switch (event.type) {
      case "live":
        setLiveTurn(event.chatId, event.live);
        return;
      case "grant":
        // A chat with its own context never writes a grant into the workspace on screen.
        if (!context) host.onGrant(event.target === null ? { tool: event.tool } : { tool: event.tool, target: event.target });
        return;
      case "approval":
        context?.onApproval?.({ id: event.id, tool: event.tool, target: event.target, reason: event.reason }, event.chatId);
        return;
      case "researchPlan":
        drafted.set(event.id, event.plan);
        return;
      case "sandbox": {
        // After a reload the turn's mode is unknown here, so its commands are placed as an Ask chat's, never wider.
        const turn = turnPlaces.get(event.chatId) ?? { yolo: false, place: undefined };
        const read = host.commandPlace;
        answerSandbox(api, event, { commandPlace: read && (() => read(turn.yolo)), sandboxSettled: host.sandboxSettled, setUpSandbox: host.setUpSandbox }, turn.place);
        return;
      }
      case "subagentState": {
        const { stepId } = event;
        opened.set(event.runId, (opened.get(event.runId) ?? new Set()).add(stepId));
        syncRemoteSubagent(stepId, event.active, event.pending, {
          stop: () => void api.stopSubagent({ stepId }).catch(sent),
          message: (text) => void api.messageSubagent({ stepId, text }).catch(sent),
        });
        return;
      }
      case "done":
      case "failed":
        // A run that failed or was cut off sends no last word for its children, so their cards stop taking input here.
        clearRemoteSubagents(opened.get(event.runId) ?? []);
        opened.delete(event.runId);
        setLiveTurn(event.chatId, null);
        return;
    }
  }

  // The skill card reports that it is done (saved, discarded or dismissed), and the offer leaves the chat.
  const onSkillDone = (event: Event) => {
    const { chatId, messageId } = (event as CustomEvent<{ chatId: string; messageId: string }>).detail;
    send({ type: "dismissNotice", chatId, messageId });
  };
  let attached = false;

  /** Listens to Rust until the returned stop, and attaches once: a manager React made and threw away stays silent. */
  function start() {
    const stops = [
      api.onTasks(onTasks),
      api.onEvent(onEvent),
      window.draggy!.chats.onState((event) => {
        if (event.queue) setQueue(event.chatId, event.queue);
        if (event.steers) setSteers(event.chatId, event.steers);
        sessions.applyStored(event);
      }),
      watchCoreCommands(),
    ];
    window.addEventListener(SKILL_DRAFT_DONE_EVENT, onSkillDone);
    if (!attached) {
      attached = true;
      // Queues the web runtime kept in this browser go to Rust once; localStorage stays as it is.
      void importWebQueues()
        .then(() => call({ type: "attach" }))
        .then((snapshot) => {
          const known = snapshot as CoreTaskSnapshot | undefined;
          if (!known) return;
          queues = known.queues;
          steers = known.steers;
          setRunning(known.running);
          for (const listener of [...queueListeners]) listener();
          for (const listener of [...steerListeners]) listener();
        })
        .catch(swallowed("chat", "the window starts with nothing running"));
    }
    return () => {
      for (const stop of stops) stop();
      window.removeEventListener(SKILL_DRAFT_DONE_EVENT, onSkillDone);
    };
  }

  const forward = (command: CoreTaskCommand) => send(command);

  /** A history change Rust may still refuse: the answer is Rust's, so the caller can say why nothing changed. */
  async function rewrite(command: Extract<CoreTaskCommand, { type: "editMessage" | "rewindTo" }>) {
    if (busy(command.chatId)) return false;
    return Boolean(await call(command).catch(swallowed("chat", "the main process already logged this call", false)));
  }

  return {
    start,
    configure,
    // Turns start in Rust; nothing in the window calls this.
    run: async () => {},
    send: (chatId, content, attachments, typedText, agent) =>
      forward({ type: "send", chatId, content, attachments, typedText, agent, title: titleFor(content, attachments, typedText) }),
    sendNow: (chatId, content, attachments, typedText, agent) =>
      forward({ type: "sendNow", chatId, content, attachments, typedText, agent, title: titleFor(content, attachments, typedText) }),
    enqueue: (chatId, content, attachments, typedText, agent) =>
      forward({ type: "enqueue", chatId, content, attachments, typedText, agent, title: titleFor(content, attachments, typedText) }),
    steer: (chatId, content) => forward({ type: "steer", chatId, content, title: titleFor(content) }),
    unsteer: (chatId, index) => {
      const notes = steers[chatId] ?? [];
      if (index < 0 || index >= notes.length) return false;
      setSteers(chatId, notes.filter((_, at) => at !== index));
      // By its words: a note Rust's turn read meanwhile shifts the others, so an index could name a different one.
      forward({ type: "unsteer", chatId, note: notes[index] });
      return true;
    },
    editQueued: (chatId, id, content, typedText, agent) => forward({ type: "editQueued", chatId, id, content, typedText, agent }),
    removeQueued: (chatId, id) => forward({ type: "removeQueued", chatId, id }),
    restoreQueued: (chatId, items) => forward({ type: "restoreQueued", chatId, items }),
    moveQueued: (chatId, id, offset) => forward({ type: "moveQueued", chatId, id, offset }),
    sendQueuedNow: (chatId, id) => forward({ type: "sendQueuedNow", chatId, id }),
    stop: (chatId) => forward({ type: "stop", chatId }),
    forget: (chatId) => forward({ type: "forget", chatId }),
    stopAll: () => forward({ type: "stopAll" }),
    regenerate: (chatId, index) => forward({ type: "regenerate", chatId, index }),
    // Refused while the chat runs or waits in the engine line, as Rust decides.
    editMessage: (chatId, index, content) => rewrite({ type: "editMessage", chatId, index, content }),
    rewindTo: (chatId, index) => rewrite({ type: "rewindTo", chatId, index }),
    switchVersion: (chatId, index, version) => forward({ type: "switchVersion", chatId, index, version }),
    continueGeneration: (chatId) => forward({ type: "continue", chatId }),
    resumeResearch: (chatId, runId, content) => forward({ type: "resumeResearch", chatId, runId, content, title: titleFor(content) }),
    dismissOutOfContext: (chatId) => forward({ type: "dismissOutOfContext", chatId }),
    turnBaseOf: (chatId) => turnBase(host, chatId, contexts.get(chatId)),
    setChatContext: (chatId, context) => {
      if (context) contexts.set(chatId, context);
      else contexts.delete(chatId);
      forward({ type: "chatContext", chatId, context: context ? serialContext(context) : null });
    },
    answerApproval: (approvalId, choice) =>
      void api.approve({ approvalId, kind: "tool", answer: choice }).catch(swallowed("agent", "an answer to a turn that ended is dropped")),
    answerQuestion: (questionId, reply) => {
      const plan = drafted.get(questionId);
      drafted.delete(questionId);
      const answered = plan
        ? api.approve({ approvalId: questionId, kind: "research", plan: approvedPlan(reply, plan) })
        : api.answer({ questionId, reply });
      void answered.catch(swallowed("agent", "an answer to a turn that ended is dropped"));
    },
    compact: async (chatId) => {
      // Rust answers at once and `folded` says how it went, so the chat's next commands, Stop among them, never wait.
      let heard: (outcome: CompactOutcome) => void = () => {};
      const done = new Promise<CompactOutcome>((resolve) => (heard = resolve));
      folding.set(chatId, [...(folding.get(chatId) ?? []), heard]);
      const started = (await call({ type: "compact", chatId }).catch(swallowed("chat", "the main process already logged this call"))) as CoreFoldStart | undefined;
      if (started === "folding") return done;
      const left = (folding.get(chatId) ?? []).filter((waiting) => waiting !== heard);
      if (left.length > 0) folding.set(chatId, left);
      else folding.delete(chatId);
      return started ?? "failed";
    },
    measure: async (chatId, draft, attachments, options) => {
      const model = host.getModel();
      const session = host.getSession(chatId);
      if (!model || running.includes(chatId)) return null;
      const messages: Message[] = modelHistory(session?.messages ?? []);
      if (draft.trim() || attachments.length > 0) messages.push({ id: DRAFT_ID, role: "user", content: draft, attachments });
      const measurement = await measureTurn(
        {
          model,
          settings: applyPersona(settingsForChat(host, chatId, contexts.get(chatId)), chatPersona(chatId)),
          environment: applyPersonaToEnvironment(host.getEnvironment(), chatPersona(chatId)),
          messages,
          compaction: session?.compaction,
          workspaceId: session?.workspaceId ?? host.getWorkspaceId(),
          noLimits: noLimitsOf(chatId, session).noLimits,
        },
        options,
      );
      if (measurement) lastMeasurement = { chatId, key: measuredFor(model, messages), measurement };
      return measurement;
    },
    appendMessage: (chatId, message, title) => forward({ type: "append", chatId, message, title }),
    isRunning: (chatId) => running.includes(chatId),
    running: () => running,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    queues: () => queues,
    subscribeQueues: (listener) => {
      queueListeners.add(listener);
      return () => {
        queueListeners.delete(listener);
      };
    },
    pendingSteers: () => steers,
    subscribeSteers: (listener) => {
      steerListeners.add(listener);
      return () => {
        steerListeners.delete(listener);
      };
    },
  };

  /** A chat that runs, or whose message waits in the engine line, which Rust marks as generating. */
  function busy(chatId: string) {
    return running.includes(chatId) || Boolean(host.getSession(chatId)?.isGenerating);
  }
}

function serialContext(context: ChatContext): CoreChatContext {
  return {
    workspaceId: context.workspaceId,
    model: context.model,
    permissionMode: context.permission?.mode ?? context.getPermission?.().mode,
    ...(context.getPermission && !context.permission ? { followsProjectMode: true } : {}),
    unattended: Boolean(context.unattended),
    endsWithTurn: Boolean(context.endsWithTurn),
  };
}

/** Hands the queues the web runtime kept in localStorage to Rust, the first time the core runtime starts. */
async function importWebQueues() {
  try {
    if (localStorage.getItem(QUEUES_IMPORTED_KEY)) return;
  } catch (error) {
    logSwallow("chat", error, "without storage there is nothing to import");
    return;
  }
  const kept = loadQueues();
  const files = await readFiles(kept);
  const stored = Object.fromEntries(
    Object.entries(kept).map(([chatId, queue]) => [
      chatId,
      withFiles(queue, files).map(({ id, content, attachments, typedText, agent }) => ({ id, content, attachments, typedText, agent })),
    ]),
  );
  const answer = await window.draggy?.chats?.importQueues(stored);
  if (!answer?.success) return;
  try {
    localStorage.setItem(QUEUES_IMPORTED_KEY, "1");
  } catch (error) {
    logSwallow("chat", error, "the import runs again next time, and skips chats that already have a queue");
  }
}

const chains = new Map<string, Promise<unknown>>();

/** Resolves once every write the window has sent to Rust has been answered. */
export async function chatWritesSettled(): Promise<void> {
  await Promise.all([...chains.values()]);
}

/** Runs `step` after the last write the window sent for `chatId`, so Rust sees a chat's commands and field writes
 * in the order they were made. */
export function inChatOrder<T>(chatId: string, step: () => Promise<T>): Promise<T> {
  const run = (chains.get(chatId) ?? Promise.resolve()).then(step, step);
  const settled = run.then(
    () => undefined,
    () => undefined,
  );
  chains.set(chatId, settled);
  void settled.then(() => {
    if (chains.get(chatId) === settled) chains.delete(chatId);
  });
  return run;
}

/** Runs `step` once, after the last write the window sent for any of these chats. */
export function inOrderOfChats<T>(chatIds: string[], step: () => Promise<T>): Promise<T> {
  const run = Promise.all(chatIds.map((id) => chains.get(id))).then(step);
  for (const id of chatIds) void inChatOrder(id, () => run);
  return run;
}


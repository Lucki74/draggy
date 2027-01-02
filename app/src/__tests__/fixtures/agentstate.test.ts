// Golden fixtures for the agent state machines: compaction, context breakdown, resume, tool channel, live
// turns, the task manager and its queue. Each case is driven through the TypeScript reference below. core/crates/agent/tests/
// agentstate.rs runs the same JSON through the Rust port, so both must agree.
import type { BudgetStop } from "../../stats/budgetGuard";
import fs from "node:fs";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  COMPACT_RESERVE_MAX,
  COMPACT_RESERVE_SHARE,
  KEEP_RECENT_MESSAGES,
  MIN_FOLD_MESSAGES,
  SUMMARY_CHAR_BUDGET,
  appendSummary,
  buildCondenseMessages,
  buildSummaryMessages,
  compactionSurvives,
  conversationChars,
  foldedTokens,
  messageChars,
  planCompaction,
  planManualCompaction,
  readSummaryReply,
  renderCompactionBlock,
  renderTranscript,
  runCompaction,
  splitNotes,
  trimSummary,
} from "../../agent/compaction";
import type { CompactionPlan } from "../../agent/compaction";
import {
  MIN_COMPACT_LIMIT,
  PAID_COMPACT_CAP,
  compactBudgetChars,
  compactThreshold,
  contextDetails,
  describeContextWindow,
  formatTokenCount,
  maxLimitFor,
  measureBreakdown,
  parseTokenCount,
  tokensOf,
} from "../../agent/contextBreakdown";
import type { PromptParts } from "../../agent/contextBreakdown";
import { FALLBACK_CHARS_PER_TOKEN, charsPerToken } from "../../agent/contextFit";
import { RESUME_BUDGET, buildResumeMessage, describeCompletedWork, joinContinuation, stripWorkRecap } from "../../agent/resume";
import type { SearchStep } from "../../types";
import { readArguments } from "../../ai/llamaStream";
import { chooseChannel, looksLikeCall, readRepair, repairPrompt, repairSchema } from "../../agent/toolChannel";
import type { ToolDefinition } from "../../tools/registry";
import { getLiveTurn, setLiveTurn } from "../../agent/liveTurn";
import type { LiveTurn } from "../../agent/liveTurn";
import { createTaskManager } from "../../agent/taskManager";
import type { TaskHost } from "../../agent/taskManager";
import type { AgentRequest, AgentHost, AgentResult, WireMessage } from "../../agent/agentLoop";
import { estimateChars, toWireMessage } from "../../agent/agentLoop";
import { describeEdit, describePlan, parsePlan, samePlan, settlePlan } from "../../plan/plan";
import type { PlanItem } from "../../plan/plan";
import { isRemote, providerOf, scopeToTarget } from "../../ai/providers";
import {
  describeSkills,
  loadedSkillIds,
  renderInvokedSkill,
  renderLoadedSkills,
  renderSkill,
  skillInvocation,
} from "../../skills/skills";
import type { InstalledSkill, LoadedSkill } from "../../types";
import type { AppSettings, ChatSession, Message, MessageVersion, MetricRow, PermissionMode } from "../../types";
import type { Grant } from "../../agent/permissions";
import { driveMachine } from "./machineDrivers";
import { settleSession } from "../../storage";

const FIXTURE_DIR = path.resolve(import.meta.dirname, "../../../../shared/fixtures/agentstate");

/** Turns the task manager started, in order, so a fixture can finish, fail or ask on one of them. */
const pending = vi.hoisted(() => {
  const turns: {
    request: AgentRequest;
    host: AgentHost;
    settled: boolean;
    resolve: (result: AgentResult) => void;
    reject: (error: Error) => void;
  }[] = [];
  return turns;
});

vi.mock("../../agent/agentLoop", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../agent/agentLoop")>()),
  KEEP_ALIVE: "30m",
  runAgentTurn: (request: AgentRequest, host: AgentHost) =>
    new Promise<AgentResult>((resolve, reject) => {
      pending.push({ request, host, settled: false, resolve, reject });
    }),
}));

/** The window an automatic continuation would load, set per `finish` op. Undefined leaves the real ladder in charge. */
const ladder = vi.hoisted(() => ({ next: undefined as number | null | undefined }));

/** Windows grown before a turn, by the index the next started turn takes. */
const grown = vi.hoisted(() => [] as { at: number; modelMax: number | null; loaded: number }[]);

vi.mock("../../llama", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../llama")>();
  return {
    ...original,
    nextContextSize: (...args: Parameters<typeof original.nextContextSize>) =>
      ladder.next === undefined ? original.nextContextSize(...args) : ladder.next,
    growContext: (...args: Parameters<typeof original.growContext>) => {
      grown.push({ at: pending.length, modelMax: args[1] ?? null, loaded: args[2] ?? 0 });
      return ladder.next === undefined ? original.growContext(...args) : ladder.next;
    },
  };
});

/** Folds the task manager asked for, by the messages they were planned over. */
const planned = vi.hoisted(() => [] as { messages: unknown; manual: boolean }[]);

vi.mock("../../agent/compaction", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../agent/compaction")>();
  return {
    ...original,
    planCompaction: (...args: Parameters<typeof original.planCompaction>) => {
      planned.push({ messages: args[0], manual: false });
      return original.planCompaction(...args);
    },
    planManualCompaction: (...args: Parameters<typeof original.planManualCompaction>) => {
      planned.push({ messages: args[0], manual: true });
      return original.planManualCompaction(...args);
    },
  };
});

type Json = Record<string, unknown>;

/** JSON has no undefined: the value a driver returns is written and compared as its JSON form. */
const asJson = (value: unknown): unknown => (value === undefined ? undefined : JSON.parse(JSON.stringify(value)));

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  pending.length = 0;
});

// ---------------------------------------------------------------------------------------------------------------
// agentLoop: the pure helpers of the turn loop. A case is told apart by its input's shape.
// ---------------------------------------------------------------------------------------------------------------

const PLAN_OPS = ["parsePlan", "samePlan", "describePlan", "describeEdit", "settlePlan"];
const ROUTE_OPS = ["isRemote", "providerOf", "scopeToTarget"];
const SKILL_OPS = [
  "skillInvocation",
  "loadedSkillIds",
  "renderLoadedSkills",
  "renderInvokedSkill",
  "renderSkill",
  "describeSkills",
];

function loopCase(input: Json): unknown {
  if ("message" in input) {
    return toWireMessage(input.message as Message, input.allowImages as boolean, input.keepThinking as boolean);
  }
  if ("messages" in input && !("op" in input)) {
    return estimateChars(
      (input.messages as Json[]).map((message) => ({ role: "user", ...message }) as WireMessage),
      (input.toolChars as number | undefined) ?? 0,
    );
  }
  if (PLAN_OPS.includes(String(input.op))) {
    const items = (text: unknown) => parsePlan(String(text));
    switch (input.op) {
      case "parsePlan":
        return parsePlan(input.text as string);
      case "samePlan":
        return samePlan(items(input.left), items(input.right));
      case "describePlan":
        return describePlan(items(input.text));
      case "settlePlan": {
        const plan = (text: unknown) => (typeof text === "string" ? parsePlan(text) : null);
        return settlePlan(String(input.steps), plan(input.seen), plan(input.live));
      }
      default:
        return describeEdit(items(input.text) as PlanItem[]);
    }
  }
  if (ROUTE_OPS.includes(String(input.op))) {
    switch (input.op) {
      case "isRemote":
        return isRemote(input.model as string);
      case "providerOf":
        return providerOf(input.model as string);
      default:
        return scopeToTarget(input.messages as Json[], input.model as string);
    }
  }
  if (SKILL_OPS.includes(String(input.op))) return skillCase(input);
  throw new Error(`no agentLoop case for ${JSON.stringify(input)}`);
}

/** The skill helpers. An invocation reads as the id it starts and the request that came with it. */
function skillCase(input: Json): unknown {
  switch (input.op) {
    case "skillInvocation": {
      const found = skillInvocation(input.text as string, input.skills as InstalledSkill[]);
      return found ? { id: found.skill.id, request: found.request } : null;
    }
    case "loadedSkillIds":
      return loadedSkillIds(input.messages as Message[], input.skills as InstalledSkill[]);
    case "renderLoadedSkills":
      return renderLoadedSkills(input.loaded as LoadedSkill[]);
    case "renderInvokedSkill":
      return renderInvokedSkill(input.skill as InstalledSkill, input.request as string);
    case "renderSkill":
      return renderSkill(input.skill as LoadedSkill);
    default:
      return describeSkills(input.skills as InstalledSkill[]);
  }
}

// ---------------------------------------------------------------------------------------------------------------
// compaction
// ---------------------------------------------------------------------------------------------------------------

function compactionCase(input: Json): unknown {
  const messages = (input.messages ?? []) as Message[];
  const existing = (input.existing ?? null) as CompactionPyState | null;
  switch (input.op) {
    case "constants":
      return {
        FALLBACK_CHARS_PER_TOKEN,
        COMPACT_RESERVE_SHARE,
        COMPACT_RESERVE_MAX,
        KEEP_RECENT_MESSAGES,
        MIN_FOLD_MESSAGES,
        SUMMARY_CHAR_BUDGET,
      };
    case "messageChars":
      return messageChars(input.message as Message);
    case "conversationChars":
      return conversationChars(messages, existing);
    case "planCompaction":
      return planCompaction(messages, {
        existing,
        budgetChars: input.budgetChars as number,
        ...(input.keepRecent !== undefined ? { keepRecent: input.keepRecent as number } : {}),
        ...(input.minFold !== undefined ? { minFold: input.minFold as number } : {}),
      });
    case "planManual":
      return planManualCompaction(messages, existing);
    case "foldedTokens":
      return foldedTokens(messages, input.plan as CompactionPlan, ratioOf(input));
    case "renderTranscript":
      return renderTranscript(messages, input.roomChars as number | undefined);
    case "buildSummaryMessages":
      return buildSummaryMessages((input.previous ?? null) as string | null, input.slice as Message[], input.roomChars as number | undefined);
    case "buildCondenseMessages":
      return buildCondenseMessages(input.older as string, input.roomChars as number | undefined);
    case "splitNotes":
      return splitNotes(input.summary as string);
    case "appendSummary":
      return appendSummary((input.previous ?? null) as string | null, input.addition as string);
    case "trimSummary":
      return trimSummary(input.summary as string, (input.budget ?? SUMMARY_CHAR_BUDGET) as number);
    case "renderCompactionBlock":
      return renderCompactionBlock(input.state as CompactionPyState);
    case "compactionSurvives":
      return compactionSurvives(
        (input.state ?? null) as CompactionPyState | null,
        messages,
        input.editedIndex === undefined ? undefined : (input.editedIndex as number),
      );
    case "readSummaryReply":
      return readSummaryReply(input.ok !== false, input.response as string);
    case "requestBody":
      return requestBody(input);
    case "runCompaction":
      return foldCase(input);
    default:
      throw new Error(`no compaction op ${String(input.op)}`);
  }
}

/** What the model does with one summary request: a reply, an HTTP error, a broken connection, or the user's stop. */
type ScriptedReply = { content?: string; reasoning?: string; status?: number; breaks?: boolean; stops?: boolean };

/** Runs a fold against scripted replies. Requests are told by their size and both ends, since the texts are long. */
async function foldCase(input: Json): Promise<unknown> {
  const replies = [...(input.replies as ScriptedReply[])];
  const requests: { maxTokens: number; chars: number; starts: string; ends: string }[] = [];
  const stop = new AbortController();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (_url: string, init?: RequestInit) => {
      const body = JSON.parse(String(init?.body)) as { max_tokens: number; messages: { content: string }[] };
      const asked = body.messages[1].content;
      requests.push({ maxTokens: body.max_tokens, chars: asked.length, starts: asked.slice(0, 40), ends: asked.slice(-40) });
      const reply = replies.shift();
      if (!reply) throw new Error("no reply is scripted for this request");
      if (reply.stops) stop.abort();
      if (reply.stops || reply.breaks) throw new Error("fetch failed");
      const message = { content: reply.content ?? "", reasoning_content: reply.reasoning ?? "" };
      return new Response(JSON.stringify({ choices: [{ message }] }), { status: reply.status ?? 200 });
    }),
  );
  const state = await runCompaction({
    model: "@openai/m",
    windowTokens: (input.windowTokens ?? null) as number | null,
    messages: input.messages as Message[],
    plan: input.plan as CompactionPlan,
    existing: (input.existing ?? null) as CompactionPyState | null,
    signal: stop.signal,
  }).catch(() => null);
  return {
    notes: state && { throughIndex: state.throughIndex, summary: state.summary },
    requests,
    unused: replies.length,
  };
}

type CompactionPyState = { throughIndex: number; summary: string; updatedAt: number };

/** The chat request a fold sends for a plan, captured from the stubbed provider. */
async function requestBody(input: Json): Promise<unknown> {
  let captured: unknown = null;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (_url: string, init?: RequestInit) => {
      captured = JSON.parse(String(init?.body));
      return new Response(JSON.stringify({ choices: [{ message: { content: "notes" } }] }), { status: 200 });
    }),
  );
  await runCompaction({
    model: input.model as string,
    windowTokens: null,
    messages: input.messages as Message[],
    plan: input.plan as CompactionPlan,
  });
  return captured;
}

// ---------------------------------------------------------------------------------------------------------------
// contextBreakdown
// ---------------------------------------------------------------------------------------------------------------

/** The case's characters per token; absent means the fallback, as before any real count. */
const ratioOf = (input: Json) => (input.charsPerToken ?? undefined) as number | undefined;

function contextCase(input: Json): unknown {
  switch (input.op) {
    case "tokensOf":
      return tokensOf(input.chars as number, ratioOf(input));
    case "charsPerToken":
      return charsPerToken((input.checkpoint ?? null) as { tokens: number; chars: number } | null);
    case "measureBreakdown":
      return measureBreakdown(
        input.parts as PromptParts,
        input.measured as number,
        (input.conversationChars ?? 0) as number,
        ratioOf(input),
      );
    case "describeContextWindow":
      return describeContextWindow(input.input as Parameters<typeof describeContextWindow>[0]);
    case "compactThreshold":
      return compactThreshold(
        (input.window ?? null) as number | null,
        (input.limit ?? null) as number | null,
        Boolean(input.paid),
      );
    case "compactBudgetChars":
      return compactBudgetChars(
        (input.window ?? null) as number | null,
        (input.limit ?? null) as number | null,
        Boolean(input.paid),
        (input.fixed ?? 0) as number,
        ratioOf(input),
      );
    case "compactionTrigger": {
      // The automatic fold as the task manager runs it: the budget for the window, then the plan against it.
      const budgetChars = compactBudgetChars(
        input.window as number,
        (input.limit ?? null) as number | null,
        false,
        input.fixed as number,
        ratioOf(input),
      );
      return { budgetChars, plan: planCompaction(input.messages as Message[], { existing: null, budgetChars }) };
    }
    case "maxLimitFor":
      return maxLimitFor(input.window as number);
    case "parseTokenCount": {
      const parsed = parseTokenCount(input.raw as string);
      return parsed === undefined ? "undefined" : parsed;
    }
    case "formatTokenCount":
      return formatTokenCount(input.tokens as number);
    case "contextDetails":
      return contextDetails((input.parts ?? null) as PromptParts | null, input.loaded as { id: string; name: string }[]);
    case "constants":
      return { PAID_COMPACT_CAP, MIN_COMPACT_LIMIT };
    default:
      throw new Error(`no contextBreakdown op ${String(input.op)}`);
  }
}

// ---------------------------------------------------------------------------------------------------------------
// resume
// ---------------------------------------------------------------------------------------------------------------

function resumeCase(input: Json): unknown {
  const steps = (input.steps ?? []) as SearchStep[];
  switch (input.op) {
    case "describeCompletedWork":
      return describeCompletedWork(steps, input.budget as number | undefined);
    case "buildResumeMessage":
      return buildResumeMessage(steps);
    case "joinContinuation":
      return joinContinuation(input.before as string, input.after as string);
    case "stripWorkRecap":
      return stripWorkRecap(input.text as string);
    case "constants":
      return { RESUME_BUDGET };
    default:
      throw new Error(`no resume op ${String(input.op)}`);
  }
}

// ---------------------------------------------------------------------------------------------------------------
// toolChannel
// ---------------------------------------------------------------------------------------------------------------

function toolChannelCase(input: Json): unknown {
  switch (input.op) {
    case "chooseChannel":
      return chooseChannel((input.capabilities ?? undefined) as string[] | undefined);
    case "repairSchema":
      return repairSchema(input.definitions as ToolDefinition[]);
    case "readArguments":
      return readArguments(input.text as string);
    case "repairPrompt":
      return repairPrompt(input.broken as string);
    case "readRepair":
      return readRepair(input.raw as string);
    case "looksLikeCall":
      return looksLikeCall(input.text as string, input.names as string[]);
    default:
      throw new Error(`no toolChannel op ${String(input.op)}`);
  }
}

// ---------------------------------------------------------------------------------------------------------------
// liveTurn: an ordered list of set calls, then the value each queried chat reads back.
// ---------------------------------------------------------------------------------------------------------------

function liveTurnCase(input: Json): unknown {
  const ops = input.ops as { chatId: string; live: LiveTurn | null }[];
  const query = input.query as string[];
  // The store is module-wide, so every chat a case names starts empty.
  for (const chatId of [...ops.map((step) => step.chatId), ...query]) setLiveTurn(chatId, null);
  for (const step of ops) {
    setLiveTurn(step.chatId, step.live);
  }
  const read: Record<string, unknown> = {};
  for (const chatId of input.query as string[]) {
    read[chatId] = getLiveTurn(chatId);
  }
  return read;
}

// ---------------------------------------------------------------------------------------------------------------
// taskManager: an op list over one manager, then the projected final state.
// ---------------------------------------------------------------------------------------------------------------

// One Stop hook, which a `hookNotice` op makes fail so its turn writes a hook notice.
const settings = {
  customInstructions: [],
  hooks: [{ event: "Stop", matcher: "", command: "./stop.sh", timeout: 5, enabled: true }],
  hookTrust: {},
} as unknown as AppSettings;

type TaskOp = Json & { op: string };

/** What the window's getters return. A `configure` op changes it and re-points the manager, as each render does. */
interface View {
  model: string | null;
  planModel: string | null;
  summaryModel: string | null;
  workspaceId: string;
  permissionMode: PermissionMode;
  cloud: string[];
  oneTurnAtATime: boolean;
  /** The settings pin the window size, so a context failure cannot be met by growing it. */
  fixedContext: boolean;
  /** The limit that stops a send, or null to go ahead. */
  budget: BudgetStop | null;
}

function createHost(view: View, sessions: ChatSession[]) {
  const store = new Map<string, ChatSession>();
  // A fold is planned over a session's messages, which tell which chat it was for.
  const owners = new WeakMap<Message[], string>();
  const put = (session: ChatSession) => {
    store.set(session.id, session);
    owners.set(session.messages, session.id);
  };
  for (const session of sessions) put(structuredClone(session));
  const granted: Grant[] = [];
  const recorded: MetricRow[] = [];
  const finished: string[] = [];

  const host: TaskHost = {
    getModel: () => view.model,
    getRoleModel: (role) => (role === "plan" ? view.planModel : view.summaryModel),
    getSettings: () => (view.fixedContext ? { ...settings, fixedContextSize: 8192 } : settings),
    getEnvironment: () => ({ webMode: "off", codeExecution: false, libraryReady: false }),
    getWorkspaceId: () => view.workspaceId,
    getPermission: () => ({ mode: view.permissionMode, grants: [] }),
    onGrant: (grant) => granted.push(grant),
    onFinished: (chatId) => finished.push(chatId),
    getSession: (chatId) => store.get(chatId),
    addSession: (session) => put(session),
    updateSession: (chatId, updater) => {
      const session = store.get(chatId);
      if (session) put(updater(session));
    },
    // As `useSessions` does: a turn writes its own reply by id, and a patch without one writes the last message.
    patchActiveMessage: (chatId, patch: Partial<MessageVersion>, sessionPatch?: Partial<ChatSession>, messageId?: string) => {
      const session = store.get(chatId);
      if (!session) return;
      const messages = session.messages.slice();
      const index = messageId === undefined ? messages.length - 1 : messages.findIndex((message) => message.id === messageId);
      if (index >= 0) messages[index] = { ...messages[index], ...patch } as Message;
      put({ ...session, ...sessionPatch, messages });
    },
    recordMetrics: (row) => recorded.push(row),
    t: (key) => strings[key] ?? key,
  };
  const reconfigure = () => {
    host.oneTurnAtATime = view.oneTurnAtATime;
    host.isCloud = (model) => view.cloud.includes(model);
    // Only a budget a case sets is asked, since asking makes the turn start a step later.
    host.checkBudget = view.budget === null ? undefined : () => Promise.resolve(view.budget);
  };
  reconfigure();

  return { store, host, recorded, granted, finished, owners, reconfigure };
}

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

/** The window's text for the keys the manager writes into a chat. */
const strings: Record<string, string> = {
  messageQueued: "queued {position} of {total}",
  errorFallback: "An unexpected error occurred.",
  budgetReachedDaily: "Budget reached: {spent} of {limit} daily limit spent.",
};

const stepTypes = (steps: { type: string }[] | undefined) => (steps ? steps.map((step) => step.type) : null);

/** The part of a session the fixture pins: what a person would see, without ids or clock readings. A `detail` case
 * also pins how a reply ended, the tool output it kept, the line a waiting reply shows and the steps still open. */
function projectSession(session: ChatSession, detail: boolean) {
  return {
    id: session.id,
    workspaceId: session.workspaceId ?? null,
    isGenerating: session.isGenerating,
    isOutOfContext: Boolean(session.isOutOfContext),
    compaction: session.compaction
      ? { throughIndex: session.compaction.throughIndex, summary: session.compaction.summary }
      : null,
    ...(detail ? { plan: session.plan ?? null } : {}),
    messages: session.messages.map((message) => ({
      role: message.role,
      content: message.content,
      failed: Boolean(message.failed),
      textContent: message.textContent ?? null,
      steps: stepTypes(message.steps),
      providerState: message.provider_state ?? null,
      fold: message.fold?.status ?? null,
      currentVersionIndex: message.currentVersionIndex ?? null,
      versions: (message.versions ?? []).map((version) => ({
        content: version.content,
        steps: stepTypes(version.steps),
        providerState: version.provider_state ?? null,
      })),
      ...(detail
        ? {
            error: message.error ?? null,
            errorKind: message.errorKind ?? null,
            stopped: Boolean(message.stopped),
            cut: Boolean(message.cut),
            ...(message.ending ? { ending: message.ending } : {}),
            ...(message.steps?.some((step) => step.unfinished) ? { unfinished: message.steps.filter((step) => step.unfinished).map((step) => step.id) } : {}),
            ...(message.startContext ? { startContext: message.startContext } : {}),
            interrupted: Boolean(message.interrupted),
            toolResults: message.toolResults ?? null,
            typedText: message.typedText ?? null,
            notice: message.notice ?? null,
            open: (message.steps ?? []).filter((step) => !step.isComplete).length,
            label: message.steps?.find((step) => step.type === "loading")?.content ?? null,
          }
        : {}),
    })),
  };
}

/** A `turnQueue` case is a task manager case that also pins the queues, the steering notes and what ops returned. */
async function taskCase(input: Json, withQueue = false): Promise<unknown> {
  const detail = input.detail === true;
  const view: View = {
    model: (input.model ?? null) as string | null,
    planModel: null,
    summaryModel: null,
    workspaceId: (input.workspaceId ?? "default") as string,
    permissionMode: "auto",
    cloud: [],
    oneTurnAtATime: false,
    fixedContext: false,
    budget: null,
  };
  const { store, host, recorded, granted, finished, owners, reconfigure } = createHost(view, (input.sessions ?? []) as ChatSession[]);
  // The manager reads saved queues when it is made, so a queue left by an earlier case would leak into this one.
  localStorage.clear();
  const manager = createTaskManager(host);
  const answers: Record<string, unknown> = {};
  const seen: { chatId: string; contents: string[] }[] = [];
  const returned: unknown[] = [];
  const steered: { chatId: string; notes: string[] }[] = [];
  const children: { chatId: string; model: string; ended: () => void }[] = [];
  const endings: Json[] = [];
  // Queued ids are random, so an op names a queued message by its place in the chat's queue.
  const queuedId = (op: TaskOp) => manager.queues()[op.chatId as string]?.[op.at as number]?.id ?? "missing";

  const turnFor = (chatId: string) => {
    for (let index = pending.length - 1; index >= 0; index--) {
      if (pending[index].request.chatId === chatId) return pending[index];
    }
    throw new Error(`no turn for ${chatId}`);
  };
  // `oldest` reads through the chat's first turn, which a later send may have replaced.
  const turnOf = (op: TaskOp) => {
    const turn = op.oldest ? pending.find((item) => item.request.chatId === op.chatId) : turnFor(op.chatId as string);
    if (!turn) throw new Error(`no turn for ${String(op.chatId)}`);
    return turn;
  };

  for (const op of input.ops as TaskOp[]) {
    switch (op.op) {
      case "configure": {
        const { op: _op, ...fields } = op;
        Object.assign(view, fields);
        reconfigure();
        manager.configure(host);
        await flush();
        break;
      }
      case "context": {
        const context = op.context as Json | null;
        manager.setChatContext(
          op.chatId as string,
          context && {
            workspaceId: context.workspaceId as string | undefined,
            model: context.model as string | undefined,
            unattended: context.unattended as boolean | undefined,
            permission: context.permissionMode ? { mode: context.permissionMode as PermissionMode, grants: [] } : undefined,
            // As a routine or compare column does: the context goes when its turn ends.
            onEnded: context.endsWithTurn
              ? (chatId, { aborted, failed, continuing = false }) => {
                  endings.push({ chatId, aborted, failed, continuing });
                  if (!continuing) manager.setChatContext(chatId, null);
                }
              : undefined,
          },
        );
        break;
      }
      case "send":
        manager.send(op.chatId as string, op.content as string, op.attachments as never, op.typedText as never, op.agent as never);
        await flush();
        break;
      case "regenerate":
        manager.regenerate(op.chatId as string, op.index as number | undefined);
        await flush();
        break;
      case "editMessage":
        manager.editMessage(op.chatId as string, op.index as number, op.content as string);
        break;
      case "switchVersion":
        manager.switchVersion(op.chatId as string, op.index as number, op.version as number);
        break;
      case "continue":
        manager.continueGeneration(op.chatId as string);
        break;
      case "finish": {
        const turn = pending.find((item) => item.request.chatId === op.chatId && !item.settled);
        if (!turn) throw new Error(`nothing to finish for ${String(op.chatId)}`);
        turn.settled = true;
        ladder.next = "nextWindow" in op ? (op.nextWindow as number | null) : undefined;
        turn.resolve({
          steps: [],
          textContent: "",
          exhausted: false,
          outOfContext: false,
          aborted: false,
          loops: 0,
          toolCalls: {},
          ...(op.result as Json),
        } as unknown as AgentResult);
        await flush();
        ladder.next = undefined;
        break;
      }
      case "fail": {
        const turn = pending.find((item) => item.request.chatId === op.chatId && !item.settled);
        if (!turn) throw new Error(`nothing to fail for ${String(op.chatId)}`);
        turn.settled = true;
        ladder.next = "nextWindow" in op ? (op.nextWindow as number | null) : undefined;
        const error = op.abort ? Object.assign(new Error("aborted"), { name: "AbortError" }) : new Error(op.message as string);
        turn.reject(error);
        await flush();
        ladder.next = undefined;
        break;
      }
      case "patch": {
        const turn = turnOf(op).host;
        switch (op.kind) {
          case "reply":
            turn.onPatch({ content: op.content as string, textContent: op.textContent as string, steps: op.steps as SearchStep[] });
            break;
          case "steps":
            turn.onSteps(op.steps as SearchStep[]);
            break;
          case "toolResult":
            turn.onToolResult!(op.result as string);
            break;
          case "outOfContext":
            turn.onOutOfContext(op.value as boolean, (op.info ?? undefined) as never);
            break;
          case "startContext":
            turn.onStartContext!(op.context as string);
            break;
          case "plan":
            turn.onPlan!(op.items as never);
            break;
          case "hookNotice": {
            const saved = (globalThis as { window?: unknown }).window;
            const failing = { run: async () => ({ success: true, exitCode: 1, stdout: "", stderr: "" }), cancel: async () => ({ cancelled: false }) };
            (globalThis as { window?: unknown }).window = { draggy: { hooks: failing } };
            try {
              await turn.runLifecycleHook!("Stop", false);
            } finally {
              (globalThis as { window?: unknown }).window = saved;
            }
            break;
          }
          default:
            throw new Error(`no patch kind ${String(op.kind)}`);
        }
        break;
      }
      case "childRun":
        children.push({ chatId: op.chatId as string, model: op.model as string, ended: turnFor(op.chatId as string).host.onChildRun!(op.model as string) });
        break;
      case "childEnded": {
        const at = children.findIndex((child) => child.chatId === op.chatId && child.model === op.model);
        if (at === -1) throw new Error(`no child run of ${String(op.model)} in ${String(op.chatId)}`);
        children.splice(at, 1)[0].ended();
        await flush();
        break;
      }
      case "append": {
        // As Talk mode writes a spoken turn: outside any turn, and the first one starts the chat.
        const chatId = op.chatId as string;
        const message = op.message as Message;
        if (store.has(chatId)) host.updateSession(chatId, (session) => ({ ...session, messages: [...session.messages, message] }));
        else host.addSession({ id: chatId, workspaceId: view.workspaceId, title: "title", messages: [message], updatedAt: 0, isGenerating: false });
        break;
      }
      case "ask": {
        const turn = turnFor(op.chatId as string);
        const answer = turn.host.requestApproval!({
          id: op.approvalId as string,
          tool: "write_file",
          target: "notes.md",
          reason: "This changes something outside Draggy.",
        } as never);
        answers[op.approvalId as string] = "pending";
        void answer.then((value) => {
          answers[op.approvalId as string] = value;
        });
        break;
      }
      case "answer":
        manager.answerApproval(op.approvalId as string, op.answer as never);
        await flush();
        break;
      case "grant": {
        const turn = turnFor(op.chatId as string);
        turn.host.onGrant!(op.grant as Grant);
        break;
      }
      case "seen": {
        const turn = turnFor(op.chatId as string);
        seen.push({ chatId: op.chatId as string, contents: turn.request.messages.map((message) => message.content) });
        break;
      }
      case "stop":
        manager.stop(op.chatId as string);
        await flush();
        break;
      case "stopAll":
        manager.stopAll();
        break;
      case "forget":
        manager.forget(op.chatId as string);
        await flush();
        break;
      case "enqueue":
        manager.enqueue(op.chatId as string, op.content as string, op.attachments as never, op.typedText as string | undefined, op.agent as never);
        await flush();
        break;
      case "editQueued":
        manager.editQueued(op.chatId as string, queuedId(op), op.content as string, op.typedText as string | undefined, op.agent as never);
        break;
      case "removeQueued":
        manager.removeQueued(op.chatId as string, queuedId(op));
        break;
      case "restoreQueued":
        manager.restoreQueued(op.chatId as string, op.items as never);
        await flush();
        break;
      case "moveQueued":
        manager.moveQueued(op.chatId as string, queuedId(op), op.offset as number);
        break;
      case "sendQueuedNow":
        manager.sendQueuedNow(op.chatId as string, queuedId(op));
        await flush();
        break;
      case "sendNow":
        manager.sendNow(op.chatId as string, op.content as string, op.attachments as never);
        await flush();
        break;
      case "steer":
        manager.steer(op.chatId as string, op.content as string);
        await flush();
        break;
      case "unsteer":
        returned.push(manager.unsteer(op.chatId as string, op.index as number));
        break;
      case "takeSteering":
        steered.push({ chatId: op.chatId as string, notes: turnOf(op).host.takeSteering!() });
        break;
      case "rewindTo":
        returned.push(manager.rewindTo(op.chatId as string, op.index as number));
        break;
      default:
        throw new Error(`no task op ${op.op}`);
    }
  }

  await flush();
  await flush();

  const sessions = [...store.values()].sort((a, b) => a.id.localeCompare(b.id)).map((session) => projectSession(session, detail));
  const queues = Object.fromEntries(
    Object.entries(manager.queues()).map(([chatId, queue]) => [
      chatId,
      queue.map(({ content, attachments, typedText, agent }) => ({ content, attachments, typedText, agent })),
    ]),
  );
  const queueState = withQueue ? { queues, steers: manager.pendingSteers(), steered, returned } : {};
  const ends = detail
    ? {
        started: pending.map((turn, index) => {
          const grow = grown.find((item) => item.at === index);
          return {
            chatId: turn.request.chatId,
            model: turn.request.model,
            agent: turn.request.agent ?? null,
            growFrom: grow ? { modelMax: grow.modelMax, loaded: grow.loaded } : null,
          };
        }),
        finished,
        ...(input.endings ? { endings } : {}),
        folds: planned.map((fold) => ({ chatId: owners.get(fold.messages as Message[]) ?? null, manual: fold.manual })),
      }
    : {};
  return {
    ...queueState,
    ...ends,
    sessions,
    running: [...manager.running()],
    granted,
    answers,
    recorded: recorded.map((row) => ({
      chatId: row.chatId,
      model: row.model,
      promptTokens: row.promptTokens,
      responseTokens: row.responseTokens,
      responseMs: row.responseMs,
      firstTokenMs: row.firstTokenMs ?? null,
      loadMs: row.loadMs,
      loops: row.loops,
      tools: row.tools,
      aborted: row.aborted ?? false,
    })),
    seen,
  };
}

// ---------------------------------------------------------------------------------------------------------------
// Dispatch and runner
// ---------------------------------------------------------------------------------------------------------------

/** Runs one fixture case through the TypeScript reference and returns its JSON-form result. */
export async function driveCase(area: string, input: Json): Promise<unknown> {
  // Each case starts from the same empty mocks, whether or not the test runner ran a hook between cases.
  pending.length = 0;
  planned.length = 0;
  grown.length = 0;
  ladder.next = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  switch (area) {
    case "compaction":
      return asJson(await compactionCase(input));
    case "contextBreakdown":
      return asJson(contextCase(input));
    case "resume":
      return asJson(resumeCase(input));
    case "toolChannel":
      return asJson(toolChannelCase(input));
    case "liveTurn":
      return asJson(liveTurnCase(input));
    case "taskManager":
      return asJson(await taskCase(input));
    case "turnQueue":
      return asJson(await taskCase(input, true));
    case "settle":
      return asJson(settleSession(input.session as ChatSession));
    case "agentLoop":
      return asJson(loopCase(input));
    case "projectMode":
      return asJson(await projectModeCase(input));
    default:
      return asJson(await driveMachine(area, input));
  }
}

/** Checks whether a running chat follows live project mode changes or keeps a fixed mode. */
async function projectModeCase(input: Json): Promise<(PermissionMode | null)[]> {
  const view: View = {
    model: "qwen3:8b",
    planModel: null,
    summaryModel: null,
    workspaceId: "default",
    permissionMode: "auto",
    cloud: [],
    oneTurnAtATime: false,
    fixedContext: false,
    budget: null,
  };
  const projectModes = new Map<string, PermissionMode>();
  const { host } = createHost(view, []);
  localStorage.clear();
  const manager = createTaskManager(host);
  const queried: (PermissionMode | null)[] = [];
  for (const op of input.ops as TaskOp[]) {
    if (op.op === "configure") {
      Object.assign(view, { workspaceId: op.workspaceId, permissionMode: op.permissionMode });
      projectModes.set(view.workspaceId, view.permissionMode);
      manager.configure(host);
    } else if (op.op === "context") {
      const context = op.context as Json;
      const workspaceId = (context.workspaceId as string) ?? view.workspaceId;
      manager.setChatContext(op.chatId as string, {
        workspaceId,
        ...(context.followsProjectMode
          ? { getPermission: () => ({ mode: projectModes.get(workspaceId) ?? "auto", grants: [] }) }
          : { permission: { mode: context.permissionMode as PermissionMode, grants: [] } }),
      });
    } else if (op.op === "send") {
      manager.send(op.chatId as string, op.content as string);
      await flush();
    } else if (op.op === "query") {
      const turn = pending.findLast((item) => item.request.chatId === op.chatId);
      queried.push(turn?.host.permissionMode?.() ?? null);
    }
  }
  return queried;
}

const areas = fs.existsSync(FIXTURE_DIR) ? fs.readdirSync(FIXTURE_DIR).filter((name) => name.endsWith(".json")) : [];

describe("agentstate golden fixtures", () => {
  it("has a fixture file for every area", () => {
    expect(areas.length).toBeGreaterThan(0);
  });

  for (const file of areas) {
    const fixture = JSON.parse(fs.readFileSync(path.join(FIXTURE_DIR, file), "utf8")) as {
      area: string;
      cases: { name: string; input: Json; expected: unknown }[];
    };

    describe(file, () => {
      for (const testCase of fixture.cases) {
        it(testCase.name, async () => {
          const actual = await driveCase(fixture.area, testCase.input);
          expect(actual).toEqual(testCase.expected);
        });
      }
    });
  }
});

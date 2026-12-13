import type { AgentHost, AgentRequest, AgentResult, OutOfContextInfo } from "./agentLoop";
import { chooseChannel } from "./toolChannel";
import type { LiveTurn } from "./liveTurn";
import { getModelInfo, hasCapability, needsTextModeTools, recalledCapabilities } from "../llama";
import type { GenerationMetrics } from "../llama";
import { colibriEngine, thinkingAllowed, toolLoopLimit } from "../slowMode";
import { loadProjectMemory } from "../project/load";
import type { ProjectMemory } from "../project/memory";
import { loadSkills } from "../skills/skills";
import { translations } from "../translations";
import { errorPage } from "../ai/engineErrors";
import { editedPlan, planText } from "../research/session";
import type { CommandSandbox, ToolEnvironment } from "../tools/registry";
import type { ResearchPlan } from "../research/run";
import type { PlanItem } from "../plan/plan";
import type { ProviderState } from "../ai/providers";
import { isRemote } from "../ai/providers";
import { swallowed } from "../logger";
import { generateId } from "../utils";
import { clearRemoteSubagents, syncRemoteSubagent } from "./subagentStop";
import type { AppSettings, ApprovalAnswer, CompactionState, InstalledSkill, Message, PermissionRule, SearchStep, UserQuestion, UserReply } from "../types";

/** `AgentEvent` of `src-tauri/src/agent/events.rs`: one event of a turn the app runs, named by its run and chat. */
export type CoreAgentEvent = { runId: string; chatId: string } & CoreEventBody;

export type CoreEventBody =
  | { type: "patch"; content: string; textContent: string; steps: SearchStep[] }
  | { type: "steps"; steps: SearchStep[] }
  | { type: "outOfContext"; value: boolean }
  | { type: "metrics"; metrics: GenerationMetrics }
  | { type: "live"; live: LiveTurn }
  | { type: "grant"; tool: string; target: string | null }
  | { type: "plan"; items: PlanItem[] }
  | { type: "approval"; id: string; tool: string; target: string | null; reason: string }
  | { type: "question"; id: string; question: UserQuestion }
  | { type: "researchPlan"; id: string; plan: ResearchPlan }
  | { type: "sandbox"; id: string; ask: "place" | "settled" | "setUp" }
  | { type: "subagentState"; stepId: string; active: boolean; pending: string[] }
  | { type: "childMetrics"; metrics: GenerationMetrics }
  | { type: "childRun"; model: string; active: boolean }
  | { type: "done"; result: CoreTurnResult }
  | { type: "failed"; message: string };

/** `TurnResult` of `events.rs`. */
export interface CoreTurnResult {
  content: string;
  textContent: string;
  steps: SearchStep[];
  metrics: GenerationMetrics | null;
  outOfContext: boolean;
  loops: number;
  exhausted: boolean;
  aborted: boolean;
  toolCalls: Record<string, number>;
  providerState: ProviderState | null;
  toolResults: string[];
  outOfContextInfo: OutOfContextInfo | null;
  budgetStop?: string;
}

/** How the renderer's probe found the model: `ModelProfile` of the Rust loop. */
export interface CoreModelProfile {
  toolAccess: "native" | "text" | "unavailable";
  probed: boolean;
  hasThinking: boolean;
  thinkingAllowed: boolean;
  nativeVision: boolean;
  promptProfile: "compact" | "full";
  loopLimit: number | null;
  maxContext: number | null;
  fixedContext: number | "max" | null;
  constrainedToolCalls: boolean;
  colibri: boolean;
}

/** What `agent:run` takes: `RunTurnPayload` of `src-tauri/src/ipc/agent.rs`. */
export interface CoreRunRequest {
  runId: string;
  chatId: string;
  workspaceId: string;
  correlationId?: string;
  model: string;
  profile: CoreModelProfile;
  messages: Message[];
  settings: Pick<
    AppSettings,
    | "effort"
    | "allowMaxInChat"
    | "webMode"
    | "customInstructions"
    | "browserActions"
    | "subagents"
    | "subagentConcurrency"
    | "subagentTurnLimit"
    | "subagentModelWeak"
    | "subagentModelMedium"
    | "subagentModelStrong"
  >;
  environment: ToolEnvironment;
  permission: { mode: import("../types").PermissionMode; grants?: { tool: string; target?: string }[]; rules?: PermissionRule[] } | null;
  isContinuation: boolean;
  seed: { content: string; textContent: string; steps: SearchStep[] } | null;
  compaction: CompactionState | null;
  contextBase: { tokens: number; chars: number } | null;
  plan: PlanItem[] | null;
  memory: ProjectMemory | null;
  skills: InstalledSkill[];
  unattended: boolean;
  /** Every string of the user's language, by key; the Rust tools fall back to English for the rest. */
  strings: Record<string, string>;
  /** The docs' error page in the user's language, which a failure's message links to. */
  errorPage: string;
  date: string;
  now: string;
  /** The probe of each subagent tier model other than `model`, by name. */
  subagentProfiles: Record<string, CoreModelProfile>;
}

/** The card's approve choice, as `start_research` reads it. */
const APPROVE = "approve";

/** `runAgentTurn` with the loop in the app: the turn runs in Rust, its events reach `host` as the web loop's would,
 * and the user's answers go back to the waiting turn. Rust retries quietly itself, so the caller does not. */
export async function runCoreAgentTurn(request: AgentRequest, host: AgentHost): Promise<AgentResult> {
  const api = window.draggy?.agent;
  if (!api) throw new Error("The app's agent loop is not available.");
  const runId = `run-${generateId()}`;
  const chatId = request.chatId ?? runId;
  const payload = await turnPayload(request, host, runId, chatId);
  const stop = () => void api.abort({ runId, chatId }).catch(swallowed("agent", "a turn that is already over needs no stop"));
  const opened: Opened = { subagents: new Set(), childRuns: [] };
  let unsubscribe = () => {};
  try {
    return await new Promise<AgentResult>((resolve, reject) => {
      // Listening first, and waiting for the subscription to land so no early event of the run is missed.
      const subscription = api.onEvent((event) => {
        if (event.runId !== runId) return;
        if (event.type === "done") {
          if (event.result.outOfContextInfo) host.onOutOfContext(true, event.result.outOfContextInfo);
          resolve(agentResult(event.result));
        } else if (event.type === "failed") {
          reject(new Error(event.message));
        } else {
          deliver(event, host, api, opened, request.environment.commandSandbox);
        }
      });
      unsubscribe = subscription;
      request.signal.addEventListener("abort", stop, { once: true });
      Promise.resolve(subscription.ready)
        .then(() => api.run(payload))
        .then((started) => {
          if (!started.success) reject(new Error(started.error ?? "The turn could not start."));
          // A stop pressed while the run was starting found nothing to stop.
          else if (request.signal.aborted) stop();
        }, reject);
    });
  } finally {
    unsubscribe();
    request.signal.removeEventListener("abort", stop);
    // A run that failed or was cut off sends no last word for its children, so their cards stop taking input here.
    clearRemoteSubagents(opened.subagents);
    for (const { ended } of opened.childRuns.splice(0)) ended();
  }
}

/** What a run's events opened in the window, closed when the run ends however it ends. */
interface Opened {
  subagents: Set<string>;
  childRuns: { model: string; ended: () => void }[];
}

type CoreAgentApi = NonNullable<NonNullable<Window["draggy"]>["agent"]>;

/** Hands an event of the running turn to the host. A question is answered back to Rust once the user answers it. */
function deliver(event: CoreAgentEvent, host: AgentHost, api: CoreAgentApi, opened: Opened, turnPlace: CommandSandbox | undefined) {
  const sent = swallowed("agent", "an answer to a turn that ended is dropped");
  switch (event.type) {
    case "patch":
      host.onPatch({ content: event.content, textContent: event.textContent, steps: event.steps });
      return;
    case "steps":
      host.onSteps(event.steps);
      return;
    case "outOfContext":
      host.onOutOfContext(event.value);
      return;
    case "metrics":
      host.onMetrics?.(event.metrics);
      return;
    case "live":
      host.onLive?.(event.live);
      return;
    case "grant":
      host.onGrant?.(event.target === null ? { tool: event.tool } : { tool: event.tool, target: event.target });
      return;
    case "plan":
      host.onPlan?.(event.items);
      return;
    case "approval": {
      const asked: Promise<ApprovalAnswer> =
        host.requestApproval?.({ id: event.id, tool: event.tool, target: event.target, reason: event.reason }) ?? Promise.resolve("no");
      void asked.then((answer) =>
        api.approve({ approvalId: event.id, kind: "tool", answer }).catch(sent),
      );
      return;
    }
    case "sandbox": {
      // The web loop's own reads: wait for a setup or start one, then say where commands run now.
      const done = event.ask === "settled" ? host.sandboxSettled?.() : event.ask === "setUp" ? host.setUpSandbox?.() : undefined;
      const failed = swallowed("agent", "a sandbox read that failed is answered as no answer");
      void Promise.resolve(done)
        .then(() => (host.commandPlace ? host.commandPlace() : turnPlace))
        .then(
          (place) => api.sandbox({ requestId: event.id, place: place ?? null }),
          (error: unknown) => {
            failed(error);
            return api.sandbox({ requestId: event.id, place: null, failed: true });
          },
        )
        .catch(sent);
      return;
    }
    case "question":
      void Promise.resolve(host.requestAnswer?.(event.question) ?? null).then((reply) =>
        api.answer({ questionId: event.id, reply }).catch(sent),
      );
      return;
    case "subagentState": {
      const { stepId } = event;
      opened.subagents.add(stepId);
      syncRemoteSubagent(stepId, event.active, event.pending, {
        stop: () => void api.stopSubagent({ stepId }).catch(sent),
        message: (text) => void api.messageSubagent({ stepId, text }).catch(sent),
      });
      return;
    }
    case "childMetrics":
      host.onChildMetrics?.(event.metrics);
      return;
    case "childRun": {
      if (event.active) {
        const ended = host.onChildRun?.(event.model);
        if (ended) opened.childRuns.push({ model: event.model, ended });
        return;
      }
      const index = opened.childRuns.findIndex((child) => child.model === event.model);
      if (index >= 0) opened.childRuns.splice(index, 1)[0].ended();
      return;
    }
    case "researchPlan": {
      const drafted = event.plan;
      const asked = host.requestAnswer?.({ id: event.id, text: planText(drafted), options: [APPROVE], multiple: false });
      void Promise.resolve(asked ?? null).then((reply) =>
        api
          .approve({ approvalId: event.id, kind: "research", plan: approvedPlan(reply, drafted) })
          .catch(sent),
      );
      return;
    }
  }
}

function approvedPlan(reply: UserReply | null, drafted: ResearchPlan): ResearchPlan | null {
  return reply?.choices.includes(APPROVE) ? editedPlan(reply.text, drafted) : null;
}

function agentResult(result: CoreTurnResult): AgentResult {
  return {
    content: result.content,
    textContent: result.textContent,
    steps: result.steps,
    metrics: result.metrics,
    outOfContext: result.outOfContext,
    loops: result.loops,
    exhausted: result.exhausted,
    aborted: result.aborted,
    toolCalls: result.toolCalls,
    toolResults: result.toolResults,
    ...(result.providerState ? { providerState: result.providerState } : {}),
    ...(result.budgetStop ? { budgetStop: result.budgetStop } : {}),
  };
}

/** What the Rust loop starts from. The renderer knows the model's probe, the project's memory and the skills on the
 * shelf; the tools, their registry and the prompt are worked out in Rust. */
async function turnPayload(request: AgentRequest, host: AgentHost, runId: string, chatId: string): Promise<CoreRunRequest> {
  const { model, settings, environment } = request;
  const [profile, subagentProfiles, memory, skills] = await Promise.all([
    modelProfile(model, settings),
    tierProfiles(model, settings),
    environment.hasFolder && environment.projectRoot && request.workspaceId
      ? loadProjectMemory(request.workspaceId, environment.projectRoot)
      : null,
    environment.hasSkills ? loadSkills(request.workspaceId || "default", environment.hasFolder ? "code" : "chat") : [],
  ]);
  const clock = new Date();
  return {
    runId,
    chatId,
    workspaceId: request.workspaceId ?? "",
    correlationId: request.correlationId,
    model,
    profile,
    messages: request.messages,
    settings: {
      effort: settings.effort,
      allowMaxInChat: settings.allowMaxInChat,
      webMode: settings.webMode,
      customInstructions: settings.customInstructions,
      browserActions: settings.browserActions,
      subagents: settings.subagents,
      subagentConcurrency: settings.subagentConcurrency,
      subagentTurnLimit: settings.subagentTurnLimit,
      subagentModelWeak: settings.subagentModelWeak,
      subagentModelMedium: settings.subagentModelMedium,
      subagentModelStrong: settings.subagentModelStrong,
    },
    environment,
    permission: request.permission ?? null,
    isContinuation: Boolean(request.isContinuation),
    seed: request.seed ?? null,
    compaction: request.compaction ?? null,
    contextBase: request.contextBase ?? null,
    plan: host.getPlan?.() ?? null,
    memory,
    skills,
    unattended: false,
    strings: Object.fromEntries(Object.keys(translations.en).map((key) => [key, host.t(key)])),
    errorPage: errorPage(settings.language),
    date: clock.toLocaleDateString(),
    now: clock.toLocaleTimeString(),
    subagentProfiles,
  };
}

/** `model` as the renderer's probe finds it. */
async function modelProfile(model: string, settings: AgentRequest["settings"]): Promise<CoreModelProfile> {
  const info = await getModelInfo(model);
  // A probe that failed proves nothing, so what the model said last time stands in, as in `prepareTurn`.
  const nativeTools = info ? hasCapability(info, "tools") : chooseChannel(await recalledCapabilities(model)) === "native";
  const { colibri, slow } = await colibriEngine(model);
  const loopLimit = toolLoopLimit(slow, Infinity);
  return {
    toolAccess: needsTextModeTools(info) ? "unavailable" : nativeTools ? "native" : "text",
    probed: info !== null,
    hasThinking: hasCapability(info, "thinking"),
    thinkingAllowed: thinkingAllowed(slow, settings),
    nativeVision: hasCapability(info, "vision"),
    promptProfile: info?.promptProfile ?? "compact",
    loopLimit: Number.isFinite(loopLimit) ? loopLimit : null,
    maxContext: info?.contextLength ?? null,
    fixedContext: settings.fixedContextSize ?? null,
    constrainedToolCalls: settings.constrainedToolCalls !== false,
    colibri,
  };
}

/** The probe of each tier model a child may run instead of `model`. A local one never runs, as `subagentModel` falls back. */
async function tierProfiles(model: string, settings: AgentRequest["settings"]): Promise<Record<string, CoreModelProfile>> {
  if (settings.subagents === false) return {};
  const tiers = new Set(
    [settings.subagentModelWeak, settings.subagentModelMedium, settings.subagentModelStrong]
      .map((tier) => tier?.trim() ?? "")
      .filter((tier) => tier && tier !== model && isRemote(tier)),
  );
  const probed = await Promise.all([...tiers].map(async (tier) => [tier, await modelProfile(tier, settings)] as const));
  return Object.fromEntries(probed);
}

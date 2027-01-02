// Whole-turn golden fixtures: runAgentTurn driven by the scripted model, tools and host each case describes.
// core/crates/agent/tests/agent_turn_fixtures.rs runs the same JSON through run_turn, so both loops must agree.
import fs from "node:fs";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentHost, AgentPatch } from "../../agent/agentLoop";
import type { HookDecision } from "../../agent/hooks";
import type { ToolAnnotations } from "../../agent/permissions";
import type { Band, Rater } from "../../agent/smart";
import type { ReadPage } from "../../research/passages";
import type { ToolSpec } from "../../tools/registry";
import type { AppSettings, AskedChange, Message, SearchStep } from "../../types";

type Json = Record<string, unknown>;

const FIXTURE_DIR = path.resolve(import.meta.dirname, "../../../../shared/fixtures/agentturn");

const asJson = (value: unknown): unknown => (value === undefined ? null : JSON.parse(JSON.stringify(value)));

interface FixtureTool {
  name: string;
  description: string;
  usage: string;
  parameters: Json;
  required?: string[];
  annotations?: ToolAnnotations;
  outputs?: string[];
  abortOnCall?: boolean;
  /** The place the tool posts to, which the question names. */
  destination?: string;
  /** Whether that place may belong to someone else. */
  others?: boolean;
  /** The result of a call whose place cannot be found out, which is not asked about. */
  noDestination?: string;
  /** Offered and run only where the app's own `request_outside_sandbox` is. */
  hiddenWithoutSandbox?: boolean;
  /** The type of the step the tool shows as it runs, as a real tool's own row; without it the tool shows none. */
  step?: string;
  /** How long the tool works under its row, which it shows first and completes after. */
  runMs?: number;
  /** What a call would write to a file, as the file tools say it. */
  fileChange?: AskedChange;
  /** The tool records its `steps` as the plan, as the app's own does. */
  writesPlan?: boolean;
  /** The page each call reads, by turns, which `read_url` keeps for the reply's marks. */
  pages?: ReadPage[];
}

interface FixtureCall {
  id?: string;
  name: string;
  arguments: Json;
}

interface FixturePass {
  /** The engine reports these while it reads the prompt, each `{ total, cache, processed, time_ms }`. */
  promptProgress?: Json[];
  thinking?: string[];
  content?: string[];
  toolCalls?: FixtureCall[];
  finishReason?: string;
  /** The calls arrive in a chunk of their own before the finish, as a stream hands them over while they are written. */
  streamCalls?: boolean;
  /** The first call's arguments arrive in these pieces, a chunk each, before the finish. The name is only on the first. */
  argumentPieces?: string[];
  /** `reasoning` is a provider's own count of thinking tokens, which it may report without sending the thinking. */
  counts?: { prompt?: number; eval?: number; promptMs?: number; evalMs?: number; reasoning?: number };
  /** The stream fails here: llama-server's words, or the gateway's `{ kind, message }`. */
  error?: string | Json;
  abortAfterChunks?: number;
  /** The engine refuses a request with a grammar; the pass is served to the retry without one. */
  refuseGrammar?: boolean;
  /** The engine refuses the request as too long with this body, and the pass is used up. */
  overflow?: string;
  /** The user changes the plan to this checklist while the model writes the pass. */
  planEdit?: string;
}

/** The built-in engine's window as a case sets it up. */
interface FixtureEngine {
  /** The window the engine runs at before the turn. */
  loaded?: number;
  /** A start above this many tokens runs out of memory. */
  memoryLimit?: number;
  /** An engine left running keeps this window, whatever a start asks for. */
  serves?: number;
  /** The engine's tokenizer counts this many characters a token; without it the tokenizer is not there. */
  charsPerToken?: number;
}

interface ScriptedRater {
  bands?: [string, Band][];
  error?: string;
  /** Rates this many commands and is gone for the rest, as a model removed during the turn. */
  ratesOnly?: number;
}

/** A stand-in for the risk model: rates a part by the first listed text it holds, or fails. */
function scriptedRater({ bands = [], error, ratesOnly = Infinity }: ScriptedRater): Rater {
  let left = ratesOnly;
  return async (segment) => {
    if (error || left-- <= 0) throw new Error(error ?? "missing");
    return bands.find(([text]) => segment.includes(text))?.[1] ?? "notFlagged";
  };
}

/** The server-sent events of one pass, one adapted chunk each, so a chunk count means the same on both sides. */
function passEvents(pass: FixturePass): unknown[] {
  const events: unknown[] = (pass.promptProgress ?? []).map((progress) => ({
    choices: [{ delta: { role: "assistant", content: null }, finish_reason: null }],
    prompt_progress: progress,
  }));
  for (const piece of pass.thinking ?? []) events.push({ choices: [{ delta: { reasoning_content: piece }, finish_reason: null }] });
  for (const piece of pass.content ?? []) events.push({ choices: [{ delta: { content: piece }, finish_reason: null }] });
  const calls = pass.toolCalls ?? [];
  const deltas = calls.map((call, index) => ({
    index,
    ...(call.id === undefined ? {} : { id: call.id }),
    // Arguments given as text arrive as they are, which is how a case sends broken ones.
    function: { name: call.name, arguments: typeof call.arguments === "string" ? call.arguments : JSON.stringify(call.arguments) },
  }));
  // A failing pass's calls are still arriving when the error comes.
  if (pass.error !== undefined) {
    if (calls.length > 0) events.push({ choices: [{ delta: { tool_calls: deltas }, finish_reason: null }] });
    events.push({ error: typeof pass.error === "string" ? { message: pass.error } : pass.error });
    return events;
  }
  if (pass.streamCalls) events.push({ choices: [{ delta: { tool_calls: deltas }, finish_reason: null }] });
  for (const [at, piece] of (pass.argumentPieces ?? []).entries()) {
    const named = at === 0 ? { id: calls[0].id, function: { name: calls[0].name, arguments: piece } } : { function: { arguments: piece } };
    events.push({ choices: [{ delta: { tool_calls: [{ index: 0, ...named }] }, finish_reason: null }] });
  }
  const written = pass.streamCalls || pass.argumentPieces !== undefined;
  const counts = pass.counts ?? {};
  events.push({
    choices: [{ delta: calls.length > 0 && !written ? { tool_calls: deltas } : {}, finish_reason: pass.finishReason ?? (calls.length > 0 ? "tool_calls" : "stop") }],
    usage: {
      prompt_tokens: counts.prompt ?? 120,
      completion_tokens: counts.eval ?? 40,
      ...(counts.reasoning === undefined ? {} : { draggy_usage: { reasoning: counts.reasoning, source: "reported" } }),
    },
    timings: { prompt_ms: counts.promptMs ?? 60, prompt_n: counts.prompt ?? 120, predicted_ms: counts.evalMs ?? 400, predicted_n: counts.eval ?? 40 },
  });
  return events;
}

/** Serves a pass event by event. A stop lands after `abortAfterChunks` events and ends the body as the fetch abort would.
 * `onServe` runs as each event is handed over, and nothing is read ahead, so a chunk clock moves when the loop reads. */
function passBody(pass: FixturePass, stop: () => void, onServe: () => void): ReadableStream<Uint8Array> {
  const encoder = new TextEncoder();
  const events = [...passEvents(pass), "[DONE]"];
  let served = 0;
  return new ReadableStream<Uint8Array>(
    {
      pull(controller) {
        if (pass.abortAfterChunks !== undefined && served === pass.abortAfterChunks) {
          stop();
          controller.error(new DOMException("The user aborted a request.", "AbortError"));
          return;
        }
        if (served >= events.length) {
          controller.close();
          return;
        }
        const event = events[served++];
        if (typeof event !== "string") onServe();
        controller.enqueue(encoder.encode(`data: ${typeof event === "string" ? event : JSON.stringify(event)}\n\n`));
      },
    },
    new CountQueuingStrategy({ highWaterMark: 0 }),
  );
}

/** Each language's JSON parser words an error its own way, so the cases only pin that its words are there. */
function withoutParserWords(outcome: Json): Json {
  return JSON.parse(JSON.stringify(outcome).replaceAll(/Parse error: .+?(?=\\n)/g, "Parse error: (parser)")) as Json;
}

/** A call as both loops send it: the id when there is one, the name and the parsed arguments. */
function wireCall(call: Json): Json {
  const fn = call.function as { name: string; arguments: unknown };
  const args = typeof fn.arguments === "string" ? JSON.parse(fn.arguments) : fn.arguments;
  return { id: (call.id as string | undefined) ?? null, name: fn.name, arguments: args };
}

function wireMessage(message: Json): Json {
  const toolCalls = (message.tool_calls as Json[] | undefined) ?? [];
  return {
    role: message.role,
    content: message.content,
    ...(message.thinking ? { thinking: message.thinking } : {}),
    ...(toolCalls.length > 0 ? { toolCalls: toolCalls.map(wireCall) } : {}),
    ...(message.tool_call_id ? { toolCallId: message.tool_call_id } : {}),
    ...(message.tool_name ? { toolName: message.tool_name } : {}),
  };
}

/** What a request carried, past the system prompt that `prompts.json` already pins. */
function requestShape(body: Json, windowDetails: boolean): Json {
  const messages = body.messages as Json[];
  const tools = body.tools as { function: { name: string } }[] | undefined;
  return {
    hasSystem: messages[0]?.role === "system",
    tools: tools ? tools.map((tool) => tool.function.name) : null,
    think: (body.think as boolean | undefined) ?? null,
    ...(body.thinking_level === undefined ? {} : { thinkingLevel: body.thinking_level }),
    ...(body.thinking_budget_tokens === undefined ? {} : { thinkingBudget: body.thinking_budget_tokens }),
    messages: messages.filter((message) => message.role !== "system").map(wireMessage),
    ...(windowDetails ? { numCtx: (body.options as Json).num_ctx, grammar: typeof body.grammar === "string" } : {}),
  };
}

/** A step without the ids and timings that change from run to run. */
function stepShape(step: SearchStep): Json {
  return {
    type: step.type,
    content: step.content,
    isComplete: step.isComplete,
    ...(step.hiddenTokens ? { hiddenTokens: step.hiddenTokens } : {}),
    ...(step.answer ? { answer: step.answer } : {}),
    ...(step.cited ? { cited: step.cited } : {}),
    ...(step.approval
      ? {
          approval: {
            tool: step.approval.tool,
            target: step.approval.target,
            reason: step.approval.reason,
            ...(step.approval.sandbox ? { sandbox: step.approval.sandbox } : {}),
            ...(step.approval.rerouted ? { rerouted: true } : {}),
            ...(step.approval.change ? { change: step.approval.change } : {}),
            ...(step.approval.given ? { given: step.approval.given } : {}),
            // What "Always" would remember, so a card that offers it where it must not differs.
            // Empty on a card that is no command: no lasting answer is offered for it.
            ...(step.approval.allows?.length || (!step.approval.kind && step.approval.allows) ? { allows: step.approval.allows } : {}),
          },
        }
      : {}),
  };
}

/** Capabilities the engine lists for the model, or null for a probe that could not identify it. */
function capabilitiesOf(profile: Json): string[] | null {
  const access = profile.toolAccess as string;
  if (access === "text") {
    if (profile.canThink !== null) throw new Error("a text-channel model is one the probe could not identify");
    return null;
  }
  return [
    ...(access === "native" ? ["tools"] : []),
    ...(profile.canThink ? ["thinking"] : []),
    ...(profile.nativeVision ? ["vision"] : []),
  ];
}

/** Runs one case through the TypeScript loop on a fresh module graph, so no cache carries over from the last case. */
export async function driveTurn(input: Json): Promise<Json> {
  vi.resetModules();
  // `NO_SANDBOX` is read from the browser when the app loads, so a case on a Mac says so before anything is imported.
  if (input.mac) vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Macintosh)" });
  const { runAgentTurn } = await import("../../agent/agentLoop");
  const { runWithQuietRetry } = await import("../../agent/retry");
  const { allTools, registerTool, unregisterTool } = await import("../../tools/registry");
  const { defaultSettings } = await import("../../app/settings");
  const { parsePlan, renderPlan } = await import("../../plan/plan");

  const profile = (input.profile ?? {}) as Json;
  const slow = Boolean(profile.slow);
  const model = (input.model as string | undefined) ?? (slow ? "@c1/slow-model" : "test-model");
  const maxContext = (profile.maxContext as number | undefined) ?? 32768;
  // A null fixed window leaves it on automatic.
  const fixedContext = "fixedContext" in profile ? (profile.fixedContext as number | null) : 4096;
  const engine = (input.engine ?? {}) as FixtureEngine;
  let loaded = engine.loaded ?? fixedContext ?? 4096;
  const windowDetails = Boolean(input.windowDetails);
  const spentDetails = Boolean(input.spentDetails);
  const capabilities = capabilitiesOf(profile);
  const passes = (input.passes ?? []) as FixturePass[];
  const repairs = [...((input.repairs ?? []) as string[])];
  const answers = [...((input.approvals ?? []) as string[])];
  // Where commands run, read before each command: one answer each, then the turn's own place.
  const places = input.commandPlaces ? [...(input.commandPlaces as string[])] : undefined;
  let placeReads = 0;
  const permission = input.permission as (Json & { canAsk?: boolean; rater?: ScriptedRater }) | undefined;
  const controller = new AbortController();

  const events: Json[] = [];
  const toolRuns: Json[] = [];
  const approvals: Json[] = [];
  const grants: Json[] = [];
  const requests: Json[] = [];
  let outOfContextInfo: unknown = null;
  // The plan as the chat holds it, for a case that starts with one.
  let plan = typeof input.plan === "string" ? parsePlan(input.plan) : null;

  vi.spyOn(Date.prototype, "toLocaleDateString").mockReturnValue(String(input.date));
  vi.spyOn(Date.prototype, "toLocaleTimeString").mockReturnValue(String(input.now));
  // Every read moves past the 50 ms stream throttle, as the Rust driver's clock does. With `streamMs` time moves only
  // as the model serves a chunk, so a case can place a failure inside or past the throttle.
  const streamMs = input.streamMs as number | undefined;
  let clock = 1000;
  vi.spyOn(performance, "now").mockImplementation(() => (streamMs === undefined ? (clock += 60) : clock));
  const served = () => {
    if (streamMs !== undefined) clock += streamMs;
  };
  // A case that compares `timings` reads the steps' wall clock from the same time.
  if (input.timings) vi.spyOn(Date, "now").mockImplementation(() => clock);

  const [instanceId, modelId] = model.startsWith("@") ? model.slice(1).split("/") : [null, null];
  vi.stubGlobal("window", {
    draggy: {
      projectFiles: { turn: async () => ({ success: true, files: input.projectFiles }) },
      gguf: {
        status: async () => ({ running: true, model, contextSize: loaded }),
        listModels: async () => (capabilities === null ? [] : [{ filename: model, contextLength: maxContext, capabilities }]),
        start: async ({ contextSize }: { contextSize: number }) => {
          if (contextSize === loaded) return { success: true, alreadyRunning: true, contextSize };
          if (engine.memoryLimit !== undefined && contextSize > engine.memoryLimit) return { success: false, error: "out of memory" };
          loaded = engine.serves ?? contextSize;
          return { success: true, contextSize: loaded };
        },
      },
      ...(instanceId
        ? {
            providers: {
              list: async () => [{ id: instanceId, type: slow ? "colibri" : "openai", kind: "local", promptProfile: "compact" }],
              models: async () => ({ success: true, models: [{ id: modelId, contextLength: maxContext, capabilities: capabilities ?? [], unknown: profile.canThink === null ? ["thinking"] : [], efforts: (profile.efforts as string[] | undefined) ?? null }] }),
            },
            colibri: { status: async () => ({ engine: { slow } }) },
          }
        : {}),
    },
  });

  let passIndex = 0;
  vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
    // Without a tokenizer both loops size the wire by the same fallback ratio.
    if (url === "draggy-ai://tokenize") {
      if (engine.charsPerToken === undefined) return new Response("", { status: 404 });
      const { content } = JSON.parse(String(init?.body)) as { content: string };
      return new Response(JSON.stringify({ tokens: new Array(Math.ceil(content.length / engine.charsPerToken)).fill(0) }), { status: 200 });
    }
    if (url !== "draggy-ai://chat") throw new Error(`unexpected fetch to ${url}`);
    const body = JSON.parse(String(init?.body)) as Json;
    if (body.response_format) {
      const reply = repairs.shift();
      if (reply === undefined) throw new Error("the fixture has no repair reply left");
      return new Response(JSON.stringify({ choices: [{ message: { content: reply } }] }), { status: 200 });
    }
    requests.push(requestShape(body, windowDetails));
    const pass = passes[passIndex];
    if (!pass) throw new Error(`the fixture has no pass ${passIndex + 1}`);
    if (pass.refuseGrammar && typeof body.grammar === "string") return new Response("failed to parse grammar", { status: 400 });
    passIndex += 1;
    if (pass.planEdit !== undefined) plan = parsePlan(pass.planEdit);
    if (pass.overflow !== undefined) return new Response(pass.overflow, { status: 400 });
    return new Response(passBody(pass, () => controller.abort(), served), { status: 200 });
  });

  // The app's own rule for when a request to leave the sandbox is there, read from its spec; its tools leave again.
  const before = new Set(allTools().map((spec) => spec.name));
  const { registerCommandTools } = await import("../../tools/commands");
  registerCommandTools();
  const outsideAvailable = allTools().find((spec) => spec.name === "request_outside_sandbox")?.available;
  for (const spec of allTools()) if (!before.has(spec.name)) unregisterTool(spec.name);

  for (const tool of (input.tools ?? []) as FixtureTool[]) {
    // A case that sets `subagent` runs its children through the app's own tool.
    if (input.subagent && tool.name === "run_subagent") {
      (await import("../../tools/subagent")).registerSubagentTools();
      continue;
    }
    const outputs = [...(tool.outputs ?? [])];
    const pages = [...(tool.pages ?? [])];
    const spec: ToolSpec = {
      name: tool.name,
      group: "files",
      description: tool.description,
      parameters: tool.parameters as ToolSpec["parameters"],
      required: tool.required ?? [],
      usage: tool.usage,
      annotations: tool.annotations ?? {},
      ...(tool.hiddenWithoutSandbox ? { available: outsideAvailable } : {}),
      ...(tool.fileChange ? { change: () => tool.fileChange! } : {}),
      ...(tool.destination || tool.noDestination
        ? { destination: async () => (tool.noDestination ? { refused: tool.noDestination } : { target: tool.destination!, others: tool.others }) }
        : {}),
      run: async (args, context) => {
        toolRuns.push({ name: tool.name, args: asJson(args) });
        events.push({ type: "tool", name: tool.name, args: asJson(args) });
        const page = pages.shift();
        const stepId = page ? `${tool.name}-${page.url}` : `${tool.name}-step`;
        if (tool.step) context.pushStep({ id: stepId, type: tool.step as SearchStep["type"], content: tool.name, isComplete: tool.runMs === undefined });
        if (tool.step && tool.runMs !== undefined) {
          clock += tool.runMs;
          events.push({ type: "toolDone", name: tool.name });
          context.patchStep(stepId, { isComplete: true });
        }
        const mark = page && context.webMarks?.add(page);
        if (page && mark) context.patchStep(stepId, { cited: { id: mark, title: page.title, url: page.url, passages: [] } });
        if (tool.abortOnCall) controller.abort();
        if (tool.writesPlan) context.onPlan?.(parsePlan(String(args.steps)));
        const output = outputs.shift();
        if (output === undefined) throw new Error(`the fixture tool ${tool.name} has no output left`);
        return output;
      },
    };
    registerTool(spec);
  }

  // What the reply shows, as the task manager's message holds it, for the quiet retry's "wrote anything".
  let shown: AgentPatch = { content: "", textContent: "", steps: [] };
  // The kinds of the steps last shown, by a patch or a sync, so a sync that changes nothing on screen is not kept.
  let shownKinds = "";
  // A case that sets `recordWaits` keeps what the row of a load or a prompt being read says, and when it goes.
  let shownWait: Json | null = null;
  const noteWait = (steps: SearchStep[]) => {
    const step = steps.find((candidate) => candidate.type === "loading");
    const wait = step ? { content: step.content, loaded: step.loaded ?? false, prompt: step.prompt ?? null, retry: step.retry !== undefined } : null;
    if (!input.recordWaits || JSON.stringify(wait) === JSON.stringify(shownWait)) return;
    shownWait = wait;
    events.push({ type: "modelWait", shows: wait });
  };
  // A case that sets `recordLive` keeps what the row of a call still being written says: its tool and arguments so far.
  let shownLive: Json | null = null;
  const noteLive = (steps: SearchStep[]) => {
    const step = steps.find((candidate) => candidate.type === "tool_call");
    if (!input.recordLive || !step?.liveArgs) return;
    const entries = step.liveArgs.entries.map(({ key, value, kind, open }) => ({ key, value, kind, open }));
    const live = { tool: step.tool ?? null, entries, complete: step.liveArgs.complete };
    if (JSON.stringify(live) === JSON.stringify(shownLive)) return;
    shownLive = live;
    events.push({ type: "liveCall", shows: live });
  };
  const host: AgentHost = {
    t: (key) => key,
    onPatch: (patch) => {
      shown = patch;
      noteWait(patch.steps);
      noteLive(patch.steps);
      // A snapshot taken while a thought or reply streams depends on timing; the settled ones are compared.
      if (patch.steps.some((step) => (step.type === "thinking" || step.type === "text") && !step.isComplete)) return;
      shownKinds = JSON.stringify(patch.steps.map((step) => step.type));
      const shape = { type: "patch", textContent: patch.textContent, stepTypes: patch.steps.map((step) => step.type) };
      const last = events[events.length - 1];
      if (JSON.stringify(last) !== JSON.stringify(shape)) events.push(shape);
    },
    onSteps: (steps) => {
      shown = { ...shown, steps };
      noteWait(steps);
      noteLive(steps);
      // A case that sets `recordSteps` also keeps each settled list a sync shows, as the patches are kept.
      if (!input.recordSteps || steps.some((step) => (step.type === "thinking" || step.type === "text") && !step.isComplete)) return;
      const kinds = steps.map((step) => step.type);
      if (JSON.stringify(kinds) === shownKinds) return;
      shownKinds = JSON.stringify(kinds);
      events.push({ type: "steps", stepTypes: kinds });
    },
    onStartContext: (context) => {
      events.push({ type: "startContext", context });
    },
    onOutOfContext: (outOfContext, info) => {
      events.push({ type: "outOfContext", value: outOfContext });
      outOfContextInfo = info ?? null;
    },
    onMetrics: (metrics) => {
      events.push({ type: "metrics", promptTokens: metrics?.promptTokens ?? null, responseTokens: metrics?.responseTokens ?? null });
    },
    onGrant: (grant) => {
      const shape = { tool: grant.tool, target: grant.target ?? null };
      grants.push(shape);
      events.push({ type: "grant", ...shape });
    },
    ...(typeof input.plan === "string" ? { getPlan: () => plan, onPlan: (items) => void (plan = items) } : {}),
    ...(places
      ? {
          commandPlace: async () => {
            // The user stops the turn during this read, counted from 1.
            if (++placeReads === input.stopAtPlace) controller.abort();
            return (places.shift() ?? (input.environment as Json | undefined)?.commandSandbox) as never;
          },
          sandboxSettled: async () => void events.push({ type: "sandboxSettled" }),
          setUpSandbox: async () => void events.push({ type: "sandboxSetUp" }),
        }
      : {}),
    ...(input.toolHooks
      ? {
          runHooks: async (event, tool) => {
            events.push({ type: "hook", event, tool });
            const hook = (input.toolHooks as Json)[event] as (HookDecision & { tools?: string[] }) | undefined;
            if (!hook || (hook.tools && !hook.tools.includes(tool))) return { action: "continue" };
            const { tools: _tools, ...decision } = hook;
            return decision as HookDecision;
          },
        }
      : {}),
    ...(input.lifecycleHooks
      ? {
          runLifecycleHook: async (event) => {
            events.push({ type: "hook", event });
            return { action: "continue", ...(event === "SessionStart" && input.startHookSays ? { context: input.startHookSays as string } : {}) };
          },
        }
      : {}),
    ...(permission?.rater ? { rateCommand: scriptedRater(permission.rater) } : {}),
    ...(permission?.canAsk === false
      ? {}
      : {
          requestApproval: async (request) => {
            const shape = { tool: request.tool, target: request.target, reason: request.reason };
            approvals.push(shape);
            // What the card on screen shows of the change, or of the call, while it waits.
            const { change, given } = shown.steps.at(-1)?.approval ?? {};
            events.push({ type: "approval", ...shape, ...(change ? { change } : {}), ...(given ? { given } : {}) });
            const answer = answers.shift();
            if (answer === undefined) throw new Error("the fixture has no approval answer left");
            return answer as never;
          },
        }),
  };

  const settingsInput = (input.settings ?? {}) as Partial<AppSettings>;
  const settings: AppSettings = {
    ...defaultSettings,
    modelName: model,
    ...settingsInput,
    fixedContextSize: fixedContext,
    constrainedToolCalls: settingsInput.constrainedToolCalls === true,
    memoryEnabled: false,
  };
  const environment = { webMode: "on", codeExecution: false, libraryReady: false, hasSkills: false, ...((input.environment ?? {}) as Json) };
  if (input.abortBeforeStart) controller.abort();

  const turn = () =>
    runAgentTurn(
      {
        model,
        settings,
        environment: environment as never,
        ...(input.projectFiles ? { workspaceId: "thesis" } : {}),
        messages: input.messages as Message[],
        isContinuation: Boolean(input.isContinuation),
        seed: (input.seed ?? null) as never,
        compaction: (input.compaction ?? null) as never,
        webMarks: Boolean(input.webMarks),
        ...(permission ? { permission: { mode: permission.mode as never, grants: (permission.grants ?? []) as never, rules: (permission.rules ?? []) as never } } : {}),
        signal: controller.signal,
      },
      host,
    );
  // Under the quiet retry a case also pins what the reply showed last, which is what a failed turn leaves on screen.
  const shownShape = () => (input.quietRetry ? { shown: { textContent: shown.textContent, steps: shown.steps.map(stepShape) } } : {});
  try {
    // The waits are logged, not slept, as the Rust driver logs them.
    const result = input.quietRetry
      ? await runWithQuietRetry(turn, {
          signal: controller.signal,
          wroteAnything: () =>
            Boolean(shown.content.trim() || shown.textContent.trim() || shown.steps.some((step) => step.type !== "loading" && step.type !== "thinking")),
          showSteps: (steps) => host.onPatch({ content: "", textContent: "", steps }),
          text: host.t,
          wait: async (ms) => {
            events.push({ type: "wait", ms });
          },
        })
      : await turn();
    return {
      outcome: "ok",
      requests,
      result: asJson({
        content: result.content,
        textContent: result.textContent,
        loops: result.loops,
        exhausted: result.exhausted,
        aborted: result.aborted,
        outOfContext: result.outOfContext,
        ...(result.ending ? { ending: result.ending } : {}),
        toolCalls: result.toolCalls,
        steps: result.steps.map((step) => ({
          ...stepShape(step),
          ...(input.timings ? { startedAt: step.startedAt ?? null, tookMs: step.tookMs ?? null } : {}),
        })),
        toolRuns,
        approvals,
        grants,
        ...(plan ? { plan: renderPlan(plan) } : {}),
        ...(windowDetails ? { toolResults: result.toolResults ?? [], outOfContextInfo } : {}),
        // What the turn spent, which its statistics row and the budget count.
        ...(spentDetails ? { spent: result.metrics ? { promptTokens: result.metrics.promptTokens, responseTokens: result.metrics.responseTokens } : null } : {}),
      }),
      // With time standing still the Rust loop holds a pass's last events back, so a `timings` case keeps the tools' own.
      events: input.timings ? events.filter((event) => ["tool", "toolDone", "steps"].includes(String(event.type))) : events,
      ...shownShape(),
    };
  } catch (error) {
    return { outcome: "error", error: error instanceof Error ? error.message : String(error), requests, events, ...shownShape() };
  }
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const files = fs.existsSync(FIXTURE_DIR) ? fs.readdirSync(FIXTURE_DIR).filter((name) => name.endsWith(".json")).sort() : [];

describe("agentturn golden fixtures", () => {
  it("has fixture files", () => {
    expect(files.length).toBeGreaterThan(0);
  });

  for (const file of files) {
    const fixture = JSON.parse(fs.readFileSync(path.join(FIXTURE_DIR, file), "utf8")) as {
      rustOnly?: string;
      cases: { name: string; input: Json; expected: Json }[];
    };
    // A file this driver cannot script, such as child turns, says why in `rustOnly` and runs in Rust only.
    describe.skipIf(fixture.rustOnly !== undefined)(file, () => {
      for (const testCase of fixture.cases) {
        it(testCase.name, async () => {
          const { error, ...actual } = withoutParserWords(await driveTurn(testCase.input));
          const { errorContains, ...expected } = testCase.expected;
          // The Rust host logs what a child was given and its status; this loop starts its children itself.
          if (testCase.input.subagent) {
            expected.events = (expected.events as Json[]).filter((event) => event.type !== "childRun" && event.type !== "subagent");
            for (const step of (expected.result as { steps: Json[] }).steps) delete step.subagent;
          }
          if (errorContains !== undefined) expect(String(error)).toContain(errorContains);
          expect(actual).toEqual(expected);
        });
      }
    });
  }
});

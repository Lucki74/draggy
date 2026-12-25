import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { acquireSubagent, resetTailNotesForTests, runAgentTurn } from "../agent/agentLoop";
import { forgetContextSize, forgetModelInfo } from "../llama";
import { registerSubagentTools } from "../tools/subagent";
import { messageSubagent, pendingSubagentMessages, stopSubagent } from "../agent/subagentStop";
import { subagentMessages } from "../chat/subagentMessages";
import type { ToolEnvironment, ToolSpec } from "../tools/registry";
import { registerTools, resetRegistry } from "../tools/registry";
import type { AgentHost } from "../agent/agentLoop";
import type { AppSettings, Message, SearchStep } from "../types";
import { BROWSER_NOT_SET_UP_PROMPT } from "../prompts";

/** A parent turn that calls run_subagent, a child turn that answers, then the parent's final answer. */
const MODEL = "subagent-test-model";
const ENVIRONMENT = { webMode: "off" as const, codeExecution: false, libraryReady: false };
const SETTINGS = { subagents: true, subagentConcurrency: 2, customInstructions: [], researchModelStart: true, researchMaxDepth: "deep", researchKeep: "forever", theme: "light", accent: "vermilion", defaultEffort: "medium", codeInstructions: [], codeEffort: "medium", codeWebMode: "on", codePermissionMode: "acceptEdits", codeModel: "", libraryEnabled: true, embedModel: "", showMetrics: false, fitContext: 8192, compactLimit: null, fixedContextSize: null, webMode: "on" } as unknown as AppSettings;

interface Turn {
  content?: string;
  /** The model request fails with a server error. */
  fail?: boolean;
  toolCall?: ScriptedCall;
  /** Several calls in one reply. */
  toolCalls?: ScriptedCall[];
}

interface ScriptedCall {
  name: string;
  arguments: Record<string, unknown>;
}

/** Streams one scripted pass in llama-server's SSE shape. */
function sse(turn: Turn): Response {
  const chunks: unknown[] = [];
  const calls = turn.toolCalls ?? (turn.toolCall ? [turn.toolCall] : []);
  if (calls.length > 0) {
    chunks.push({
      choices: [{
        delta: { tool_calls: calls.map((call, index) => ({ index, id: `call_${index}`, function: { name: call.name, arguments: JSON.stringify(call.arguments) } })) },
        finish_reason: "tool_calls",
      }],
      usage: { prompt_tokens: 10, completion_tokens: 5 },
      timings: { predicted_ms: 100, predicted_n: 5, prompt_ms: 10, prompt_n: 10 },
    });
  } else {
    chunks.push({ choices: [{ delta: { content: turn.content ?? "" }, finish_reason: null }] });
    chunks.push({
      choices: [{ delta: {}, finish_reason: "stop" }],
      usage: { prompt_tokens: 10, completion_tokens: 5 },
      timings: { predicted_ms: 100, predicted_n: 5, prompt_ms: 10, prompt_n: 10 },
    });
  }
  chunks.push("[DONE]");
  const encoder = new TextEncoder();
  let index = 0;
  const body = new ReadableStream<Uint8Array>({
    pull(controller) {
      if (index >= chunks.length) return controller.close();
      controller.enqueue(encoder.encode(`data: ${typeof chunks[index] === "string" ? chunks[index] : JSON.stringify(chunks[index])}\n\n`));
      index += 1;
    },
  });
  return new Response(body, { status: 200 });
}

/** Scripts the model in order and records every request body it received. */
function scriptModel(turns: Turn[]) {
  const requests: { messages: { role: string; content: string }[]; tools?: { function: { name: string } }[] }[] = [];
  let next = 0;
  vi.stubGlobal("window", {
    draggy: {
      gguf: {
        status: async () => ({ running: true, model: MODEL, contextSize: 32768 }),
        start: async () => ({ success: true }),
        listModels: async () => [{ filename: MODEL, contextLength: 32768, blockCount: 32, architecture: "gguf", fileType: 0, capabilities: ["tools"] }],
      },
    },
  });
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    if (url !== "draggy-ai://chat") throw new Error(`unexpected fetch to ${url}`);
    requests.push(JSON.parse(String(init?.body)));
    const turn = turns[Math.min(next++, turns.length - 1)];
    if (turn.fail) return new Response("model unavailable", { status: 500 });
    return sse(turn);
  }));
  return requests;
}

function makeHost(answer: "no" | "once" = "no") {
  let steps: SearchStep[] = [];
  /** Tools that asked the user, in order. The parent's own run_subagent is always allowed. */
  const approvals: string[] = [];
  const host: AgentHost = {
    t: (key) => key,
    onPatch: (patch) => {
      steps = patch.steps;
    },
    onSteps: (next) => {
      steps = next;
    },
    onOutOfContext: () => undefined,
    onMetrics: () => undefined,
    requestApproval: async (request) => {
      if (request.tool === "run_subagent") return "once";
      approvals.push(request.tool);
      return answer;
    },
  };
  return { host, approvals, get steps() { return steps; } };
}

/** Opens the files group, which a child can only be given while the chat has it. */
const FILES_PROBE: ToolSpec = {
  name: "list_probe",
  group: "files",
  description: "Lists files.",
  parameters: {},
  required: [],
  usage: "{} -> names",
  annotations: { readOnly: true },
  run: async () => "TOOL RESULT (list_probe): settings.json",
};

const PARENT_QUESTION: Message = { id: "u1", role: "user", content: "Where is the config?" };

async function runTurn(
  settings: AppSettings = SETTINGS,
  environment: ToolEnvironment = ENVIRONMENT,
  permission?: { mode: "plan" | "ask" | "acceptEdits" | "auto" },
  answer: "no" | "once" = "no",
) {
  const host = makeHost(answer);
  const result = await runAgentTurn(
    {
      model: MODEL,
      settings,
      environment,
      messages: [PARENT_QUESTION],
      compaction: null,
      permission,
      signal: new AbortController().signal,
    },
    host.host,
  );
  return { ...host, result };
}

beforeEach(() => {
  resetTailNotesForTests();
  resetRegistry();
  registerSubagentTools();
  registerTools([FILES_PROBE]);
  forgetModelInfo(MODEL);
  forgetContextSize(MODEL);
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("run_subagent through the agent loop with a scripted model", () => {
  const SUBAGENT_CALL: Turn = {
    toolCall: { name: "run_subagent", arguments: { task: "Find the config file", label: "Config", tools: "files" } },
  };

  it("runs the child with a fresh context and returns its summary to the parent", async () => {
    const requests = scriptModel([
      SUBAGENT_CALL,
      { content: "The config is in settings.json." },
      { content: "It is settings.json." },
    ]);

    const { steps } = await runTurn();

    const child = steps.find((step) => step.type === "subagent");
    expect(child?.subagent?.status).toBe("done");
    expect(child?.subagent?.summary).toBe("The config is in settings.json.");
    expect(child?.subagent?.readOnly).toBe(true);
    expect(child?.isComplete).toBe(true);

    // The child's request holds only its task, not the parent's question.
    const childRequest = requests[1];
    const childText = JSON.stringify(childRequest.messages);
    expect(childText).toContain("Find the config file");
    expect(childText).not.toContain("Where is the config?");
    // And it cannot start another child.
    expect(childRequest.tools?.map((tool) => tool.function.name) ?? []).not.toContain("run_subagent");
  });

  it("tells only the parent where the browser can be set up, since a child never gets browser tools", async () => {
    const requests = scriptModel([SUBAGENT_CALL, { content: "Found it." }, { content: "Done." }]);
    await runTurn(SETTINGS, { ...ENVIRONMENT, webMode: "on", browserAbsence: "notSetUp" });
    const systemOf = (index: number) => requests[index].messages.find((message) => message.role === "system")?.content ?? "";
    expect(systemOf(0)).toContain(BROWSER_NOT_SET_UP_PROMPT);
    expect(systemOf(1)).not.toContain(BROWSER_NOT_SET_UP_PROMPT);
  });

  it("keeps the child's own steps nested under its step", async () => {
    scriptModel([SUBAGENT_CALL, { content: "Done." }, { content: "Final." }]);
    const { steps } = await runTurn();
    const child = steps.find((step) => step.type === "subagent");
    expect(Array.isArray(child?.subagent?.steps)).toBe(true);
    expect(steps.filter((step) => step.type === "subagent")).toHaveLength(1);
  });

  it("reports a child whose asked-for groups are all closed here, without a model call", async () => {
    const requests = scriptModel([
      { toolCall: { name: "run_subagent", arguments: { task: "Read the files", tools: "files" } } },
      { content: "Nothing to read." },
    ]);
    const { steps } = await runTurn(SETTINGS, { ...ENVIRONMENT, allowedGroups: ["agent", "web"] });
    expect(steps.some((step) => step.type === "subagent")).toBe(false);
    expect(requests).toHaveLength(2);
    expect(JSON.stringify(requests[1].messages)).toContain("no files tools enabled right now");
  });

  it("counts the child's tool calls in the parent turn's statistics", async () => {
    scriptModel([
      SUBAGENT_CALL,
      { toolCall: { name: "read_file", arguments: { path: "settings.json" } } },
      { content: "Found it." },
      { content: "Done." },
    ]);
    const { result } = await runTurn();
    expect(result.toolCalls.run_subagent).toBe(1);
    expect(result.toolCalls.read_file).toBe(1);
  });

  it("starts a child that asks to edit from a plan-mode turn with read-only tools", async () => {
    const requests = scriptModel([
      { toolCall: { name: "run_subagent", arguments: { task: "Fix the config", tools: "files", allow_edits: true } } },
      { content: "Found the config." },
      { content: "Plan only." },
    ]);
    const { steps } = await runTurn(SETTINGS, ENVIRONMENT, { mode: "plan" });
    const child = steps.find((step) => step.type === "subagent")?.subagent;
    expect(child).toMatchObject({ status: "done", readOnly: true });
    expect(JSON.stringify(requests[1].messages)).toContain("You cannot change files or run commands.");
  });

  it("tells the child that only its last message is read, and shows the plain task on its card", async () => {
    const requests = scriptModel([SUBAGENT_CALL, { content: "Found." }, { content: "Done." }]);
    const { steps } = await runTurn();
    expect(JSON.stringify(requests[1].messages)).toContain("reads only your last message, up to 4000 characters");
    expect(steps.find((step) => step.type === "subagent")?.subagent?.task).toBe("Find the config file");
  });

  const threeChildren: Turn = { toolCalls: ["a", "b", "c"].map((task) => ({ name: "run_subagent", arguments: { task, tier: "strong" } })) };

  /** Runs three children asked for in one reply and gives the most that waited on the model at once. */
  async function mostChildrenAtOnce(concurrency: number): Promise<number> {
    scriptModel([threeChildren, { content: "One." }, { content: "Two." }, { content: "Three." }, { content: "Done." }]);
    const fetchMock = vi.mocked(globalThis.fetch);
    const original = fetchMock.getMockImplementation()!;
    let live = 0;
    let most = 0;
    fetchMock.mockImplementation(async (url, init) => {
      if (url !== "draggy-ai://chat") return original(url, init);
      live += 1;
      most = Math.max(most, live);
      await new Promise((resolve) => setTimeout(resolve, 20));
      live -= 1;
      return original(url, init);
    });
    // Only children on a cloud model overlap: a local model answers one request at a time.
    const models = async () => ({ success: true, models: [{ id: "big", contextLength: 32768, capabilities: ["tools"] }] });
    forgetModelInfo("@cloud-1/big");
    Object.assign((window as unknown as { draggy: object }).draggy, { providers: { models, list: async () => [] } });
    const { steps } = await runTurn({ ...SETTINGS, subagentConcurrency: concurrency, subagentModelStrong: "@cloud-1/big" } as AppSettings);
    expect(steps.filter((step) => step.subagent?.status === "done")).toHaveLength(3);
    return most;
  }

  it("runs read-only children asked for in one reply together, up to the limit", async () => {
    expect(await mostChildrenAtOnce(2)).toBe(2);
  });

  it("gives the child only the groups asked for, never the shell tools when files only", async () => {
    const requests = scriptModel([SUBAGENT_CALL, { content: "Found." }, { content: "Done." }]);
    await runTurn();
    const names = requests[1].tools?.map((tool) => tool.function.name) ?? [];
    expect(names).not.toContain("run_command");
    expect(names).not.toContain("run_subagent");
  });

  it("refuses a child that asks for a group its parent lacks, and says which", async () => {
    const web: Turn = { toolCall: { name: "run_subagent", arguments: { task: "Look it up", label: "Web", tools: "web,files" } } };
    const requests = scriptModel([web, { content: "Done." }]);
    const { steps } = await runTurn(SETTINGS, { ...ENVIRONMENT, allowedGroups: ["agent", "files"] });
    expect(steps.some((step) => step.type === "subagent")).toBe(false);
    expect(JSON.stringify(requests[1].messages)).toContain("no web tools enabled right now");
  });

  it("refuses shell to a child that may not edit, since every shell tool can change files", async () => {
    registerTools([{ ...FILES_PROBE, name: "shell_probe", group: "shell" }]);
    const requests = scriptModel([
      { toolCall: { name: "run_subagent", arguments: { task: "Run the tests", tools: "shell" } } },
      { content: "Done." },
    ]);
    const { steps } = await runTurn(SETTINGS, { ...ENVIRONMENT, codeExecution: true });
    expect(steps.some((step) => step.type === "subagent")).toBe(false);
    expect(JSON.stringify(requests[1].messages)).toContain("shell needs allow_edits: true");
  });

  it("runs the hooks for a child's calls, naming the child's own stop and worktree", async () => {
    const tree = { id: "wt-1", settings: {} };
    scriptModel([
      { toolCall: { name: "run_subagent", arguments: { task: "List", tools: "files", allow_edits: true, worktree: true } } },
      { toolCall: { name: "list_probe", arguments: {} } },
      { content: "Blocked." },
      { content: "Done." },
    ]);
    const create = async () => ({ success: true, workspace: tree, task: { id: "t1", path: "/p/.draggy/worktrees/t1", branch: "draggy/t1" } });
    Object.assign((window as unknown as { draggy: object }).draggy, { worktree: { create, release: async () => ({ success: true }) } });
    const { host } = makeHost("once");
    const calls: { event: string; tool: string; cwd?: string; ownSignal: boolean }[] = [];
    const lifecycle: string[] = [];
    const signal = new AbortController().signal;
    host.runHooks = async (event, tool, _input, _response, child) => {
      calls.push({ event, tool, cwd: child?.cwd, ownSignal: child !== undefined && child.signal !== signal });
      return tool === "list_probe" ? { action: "deny", message: "no listing" } : { action: "continue" };
    };
    host.runLifecycleHook = async (event) => {
      lifecycle.push(event);
      return { action: "continue" };
    };
    const settings = { ...SETTINGS, subagentWorktrees: true } as AppSettings;
    await runAgentTurn({ model: MODEL, settings, environment: ENVIRONMENT, messages: [PARENT_QUESTION], workspaceId: "p", compaction: null, permission: { mode: "auto", grants: [], rules: [] }, signal }, host);
    expect(calls).toEqual([
      { event: "PreToolUse", tool: "run_subagent", cwd: undefined, ownSignal: false },
      { event: "PreToolUse", tool: "list_probe", cwd: "/p/.draggy/worktrees/t1", ownSignal: true },
      { event: "PostToolUse", tool: "run_subagent", cwd: undefined, ownSignal: false },
    ]);
    expect(lifecycle).toEqual(["SessionStart", "Stop"]);
  });

  it("reports a child that fails as a failed summary to the parent", async () => {
    // Every call after the parent's fails, so the child's retries never reach a real answer.
    scriptModel([SUBAGENT_CALL, { fail: true }]);
    const host = makeHost();
    // Fake clocks skip the real retry backoff, about 31 s for the child and the parent together.
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    let settled = false;
    // The parent's own next call fails too, so the turn rejects after the child has settled.
    const turn = expect(
      runAgentTurn({ model: MODEL, settings: SETTINGS, environment: ENVIRONMENT, messages: [PARENT_QUESTION], compaction: null, signal: new AbortController().signal }, host.host),
    ).rejects.toThrow().finally(() => { settled = true; });
    while (!settled) await vi.advanceTimersByTimeAsync(1000);
    await turn;
    const child = host.steps.find((step) => step.type === "subagent");
    expect(child?.subagent?.status).toBe("failed");
    expect(child?.subagent?.summary).toBeTruthy();
  });

  it("stops the child when the parent is stopped during it", async () => {
    const controller = new AbortController();
    scriptModel([SUBAGENT_CALL, { content: "partial" }, { content: "never" }]);
    const fetchMock = vi.mocked(globalThis.fetch);
    const original = fetchMock.getMockImplementation();
    let calls = 0;
    fetchMock.mockImplementation(async (url, init) => {
      if (url === "draggy-ai://chat") calls += 1;
      if (calls === 2) controller.abort();
      return original!(url as string, init);
    });
    const host = makeHost();
    await runAgentTurn(
      { model: MODEL, settings: SETTINGS, environment: ENVIRONMENT, messages: [PARENT_QUESTION], compaction: null, signal: controller.signal },
      host.host,
    );
    // The parent returns on stop while the child settles, so wait for the child's last patch.
    await new Promise((resolve) => setTimeout(resolve, 50));
    const child = host.steps.find((step) => step.type === "subagent");
    expect(child?.subagent?.status).toBe("stopped");
    expect(child?.isComplete).toBe(true);
  });

  it("hands the abort to a child tool still running when the parent is stopped", async () => {
    const controller = new AbortController();
    let markStarted!: () => void;
    const started = new Promise<void>((resolve) => { markStarted = resolve; });
    const probe = { seen: false };
    registerTools([{
      name: "hang_probe",
      group: "files",
      description: "Never finishes unless the run is stopped.",
      parameters: {},
      required: [],
      usage: "hang_probe()",
      annotations: { readOnlyHint: true },
      run: (_args, context) => new Promise<string>((resolve) => {
        markStarted();
        context.signal.addEventListener("abort", () => {
          probe.seen = context.signal.aborted;
          resolve("TOOL RESULT (hang_probe): stopped");
        });
      }),
    }]);
    scriptModel([SUBAGENT_CALL, { toolCall: { name: "hang_probe", arguments: {} } }, { content: "never" }]);
    const host = makeHost();
    const run = runAgentTurn(
      { model: MODEL, settings: SETTINGS, environment: ENVIRONMENT, messages: [PARENT_QUESTION], compaction: null, signal: controller.signal },
      host.host,
    );
    await Promise.race([started, new Promise((_, reject) => setTimeout(() => reject(new Error("probe never started")), 5000))]);
    controller.abort();
    await run;
    await new Promise((resolve) => setTimeout(resolve, 50));
    const child = host.steps.find((step) => step.type === "subagent");
    expect(probe.seen).toBe(true);
    expect(child?.isComplete).toBe(true);
    expect(child?.subagent?.status).toBe("stopped");
  });

  it("holds children beyond the cap until a slot frees", async () => {
    const releases: (() => void)[] = [];
    const first = acquireSubagent(true, 2);
    const second = acquireSubagent(true, 2);
    let thirdStarted = false;
    const third = acquireSubagent(true, 2).then((release) => {
      thirdStarted = true;
      releases.push(release!);
    });
    releases.push((await first)!, (await second)!);
    await Promise.resolve();
    expect(thirdStarted).toBe(false);
    releases[0]();
    await third;
    expect(thirdStarted).toBe(true);
    releases.slice(1).forEach((release) => release());
  });

  it("settles a queued child at once when stopped, without waiting for the running one", async () => {
    const running = await acquireSubagent(true, 1);
    const controller = new AbortController();
    const queued = acquireSubagent(true, 1, controller.signal);
    controller.abort();
    expect(await queued).toBeNull();
    running!();
    // The queue is empty again: a new child gets the slot straight away.
    const next = await acquireSubagent(true, 1);
    expect(next).not.toBeNull();
    next!();
  });

  it("keeps each queued child on the limit it was queued under", async () => {
    const first = (await acquireSubagent(true, 2))!;
    const second = (await acquireSubagent(true, 2))!;
    let lateStarted = false;
    // Queued under a limit of 1 while two run: it waits until both have finished.
    const late = acquireSubagent(true, 1).then((release) => {
      lateStarted = true;
      return release!;
    });
    first();
    await Promise.resolve();
    expect(lateStarted).toBe(false);
    second();
    (await late)();
    expect(lateStarted).toBe(true);
  });

  it("refuses the fifth child in a turn capped at 4, without a model call for it", async () => {
    const turns: Turn[] = [];
    for (let i = 0; i < 4; i++) turns.push(SUBAGENT_CALL, { content: "ok" });
    turns.push(SUBAGENT_CALL, { content: "Done." });
    const requests = scriptModel(turns);
    const { steps } = await runTurn({ ...SETTINGS, subagentTurnLimit: 4 });
    expect(steps.filter((step) => step.type === "subagent")).toHaveLength(4);
    // 5 parent calls, 4 child calls and the parent's reply after the refusal: no child call for the fifth.
    expect(requests).toHaveLength(10);
    expect(JSON.stringify(requests[requests.length - 1].messages)).toContain("TOOL ERROR");
  });

  it("starts every child a turn asks for when there is no limit", async () => {
    const turns: Turn[] = [];
    for (let i = 0; i < 40; i++) turns.push(SUBAGENT_CALL, { content: "ok" });
    turns.push({ content: "Done." });
    const requests = scriptModel(turns);
    const { steps } = await runTurn({ ...SETTINGS, subagentTurnLimit: null });
    expect(steps.filter((step) => step.type === "subagent" && step.subagent?.status === "done")).toHaveLength(40);
    expect(requests).toHaveLength(81);
    expect(JSON.stringify(requests[requests.length - 1].messages)).not.toContain("TOOL ERROR");
  });

  it("does not start a child when subagents are turned off", async () => {
    const requests = scriptModel([
      SUBAGENT_CALL,
      { content: "I cannot delegate." },
    ]);
    const { steps } = await runTurn({ ...SETTINGS, subagents: false } as AppSettings);
    expect(steps.some((step) => step.type === "subagent")).toBe(false);
    expect(requests.length).toBeGreaterThan(0);
  });
});

/** Probe tools that stand in for the real shell and external groups, so the gate and approvals can be seen. */
function registerShellAndExternalProbes(ran: string[]) {
  registerTools([
    {
      name: "run_command",
      group: "shell",
      description: "Runs a command.",
      parameters: { command: { type: "string", description: "command" } },
      required: ["command"],
      usage: "run_command(command)",
      annotations: { executes: true },
      run: async (args) => {
        ran.push(`run_command:${String(args.command)}`);
        return "TOOL RESULT (run_command): ran";
      },
    },
    {
      name: "mcp_probe",
      group: "external",
      description: "An external tool.",
      parameters: {},
      required: [],
      usage: "mcp_probe()",
      annotations: {},
      run: async () => {
        ran.push("mcp_probe");
        return "TOOL RESULT (mcp_probe): ran";
      },
    },
  ]);
}

describe("child tool groups follow the parent chat and its permission prompts", () => {
  const SHELL_CHILD: Turn = { toolCall: { name: "run_subagent", arguments: { task: "Build it", label: "Build", tools: "shell", allow_edits: true } } };
  const EXTERNAL_CHILD: Turn = { toolCall: { name: "run_subagent", arguments: { task: "Ask the server", label: "Server", tools: "external", allow_edits: true } } };
  const ASK = { mode: "ask" as const };

  /** Runs a parent turn in ask mode; every prompt the child raises is answered with the given answer. */
  async function runAsked(turns: Turn[], answer: "no" | "once", environment: ToolEnvironment) {
    const requests = scriptModel(turns);
    const { approvals, steps } = await runTurn(SETTINGS, environment, ASK, answer);
    return { requests, approvals, steps };
  }

  it("refuses a child shell request when the parent chat has no shell tools", async () => {
    const requests = scriptModel([SHELL_CHILD, { content: "Cannot build." }]);
    const { steps } = await runTurn(SETTINGS, ENVIRONMENT, ASK);
    expect(steps.some((step) => step.type === "subagent")).toBe(false);
    expect(requests).toHaveLength(2);
    expect(JSON.stringify(requests[1].messages)).toContain("no shell tools enabled right now");
  });

  it("refuses a child external request when the parent chat has no external tools", async () => {
    const requests = scriptModel([EXTERNAL_CHILD, { content: "Cannot ask." }]);
    const { steps } = await runTurn(SETTINGS, ENVIRONMENT, ASK);
    expect(steps.some((step) => step.type === "subagent")).toBe(false);
    expect(requests).toHaveLength(2);
    expect(JSON.stringify(requests[1].messages)).toContain("no external tools enabled right now");
  });

  it("refuses a child shell request when the parent's allowed groups close shell", async () => {
    const ran: string[] = [];
    registerShellAndExternalProbes(ran);
    const requests = scriptModel([SHELL_CHILD, { content: "Cannot build." }]);
    const { steps } = await runTurn(SETTINGS, { ...ENVIRONMENT, hasFolder: true, canRunCommands: true, commandSandbox: "vm", allowedGroups: ["agent", "files"] }, ASK);
    expect(steps.some((step) => step.type === "subagent")).toBe(false);
    expect(JSON.stringify(requests[1].messages)).toContain("no shell tools enabled right now");
    expect(ran).toEqual([]);
  });

  it("starts a child shell request when the parent chat has shell tools", async () => {
    const ran: string[] = [];
    registerShellAndExternalProbes(ran);
    const { requests, steps } = await runAsked(
      [SHELL_CHILD, { content: "Built." }, { content: "Done." }],
      "no",
      { ...ENVIRONMENT, hasFolder: true, canRunCommands: true, commandSandbox: "vm" },
    );
    expect(steps.some((step) => step.type === "subagent")).toBe(true);
    expect(JSON.stringify(requests[1].messages)).toContain("Build it");
  });

  it("asks the user before a child shell command in ask mode, and runs nothing when refused", async () => {
    const ran: string[] = [];
    registerShellAndExternalProbes(ran);
    const { approvals } = await runAsked(
      [SHELL_CHILD, { toolCall: { name: "run_command", arguments: { command: "make build" } } }, { content: "Stopped." }, { content: "Done." }],
      "no",
      { ...ENVIRONMENT, hasFolder: true, canRunCommands: true, commandSandbox: "vm" },
    );
    expect(approvals).toEqual(["run_command"]);
    expect(ran).toEqual([]);
  });

  it("asks the user before a child external call, and runs it only when allowed", async () => {
    const ran: string[] = [];
    registerShellAndExternalProbes(ran);
    const { approvals } = await runAsked(
      [EXTERNAL_CHILD, { toolCall: { name: "mcp_probe", arguments: {} } }, { content: "Stopped." }, { content: "Done." }],
      "no",
      { ...ENVIRONMENT, hasFolder: true, canRunCommands: true, commandSandbox: "vm" },
    );
    expect(approvals).toEqual(["mcp_probe"]);
    expect(ran).toEqual([]);
  });

  it("runs a child external call once the user allows it", async () => {
    const ran: string[] = [];
    registerShellAndExternalProbes(ran);
    const { approvals } = await runAsked(
      [EXTERNAL_CHILD, { toolCall: { name: "mcp_probe", arguments: {} } }, { content: "Ran." }, { content: "Done." }],
      "once",
      { ...ENVIRONMENT, hasFolder: true, canRunCommands: true, commandSandbox: "vm" },
    );
    expect(approvals).toEqual(["mcp_probe"]);
    expect(ran).toEqual(["mcp_probe"]);
  });

  it("runs a child on its tier's cloud model and falls back to the parent's for another local model", async () => {
    const tiered = { ...SETTINGS, subagentModelStrong: "@cloud-1/big", subagentModelWeak: "other-local.gguf" } as AppSettings;
    const call = (tier: string): Turn => ({ toolCall: { name: "run_subagent", arguments: { task: "Look", tier } } });
    const strong = scriptModel([call("strong"), { content: "Seen." }, { content: "Done." }]) as unknown as { model: string }[];
    await runTurn(tiered);
    expect(strong.map((request) => request.model)).toEqual([MODEL, "@cloud-1/big", MODEL]);

    const weak = scriptModel([call("weak"), { content: "Seen." }, { content: "Done." }]) as unknown as { model: string }[];
    await runTurn(tiered);
    expect(weak.map((request) => request.model)).toEqual([MODEL, MODEL, MODEL]);
  });

  it("hands a child on another model over as that model's spend, and merges one on the same model", async () => {
    const run = async (settings: AppSettings) => {
      scriptModel([{ toolCall: { name: "run_subagent", arguments: { task: "Look", tier: "strong" } } }, { content: "Seen." }, { content: "Done." }]);
      const host = makeHost();
      const children: string[] = [];
      host.host.onChildMetrics = (metrics) => children.push(`${metrics.model}:${metrics.responseTokens}`);
      const result = await runAgentTurn({ model: MODEL, settings, environment: ENVIRONMENT, messages: [PARENT_QUESTION], compaction: null, signal: new AbortController().signal }, host.host);
      return { children, responseTokens: result.metrics?.responseTokens };
    };
    expect(await run({ ...SETTINGS, subagentModelStrong: "@cloud-1/big" } as AppSettings)).toEqual({ children: ["@cloud-1/big:5"], responseTokens: 10 });
    expect(await run(SETTINGS)).toEqual({ children: [], responseTokens: 15 });

    scriptModel([{ toolCall: { name: "run_subagent", arguments: { task: "Look", tier: "strong" } } }, { content: "Seen." }, { content: "Done." }]);
    const unhosted = await runAgentTurn(
      { model: MODEL, settings: { ...SETTINGS, subagentModelStrong: "@cloud-1/big" } as AppSettings, environment: ENVIRONMENT, messages: [PARENT_QUESTION], compaction: null, signal: new AbortController().signal },
      makeHost().host,
    );
    expect(unhosted.metrics?.responseTokens).toBe(15);
  });

  it("stops a child between its tool passes once its spend and the parent's reach the budget", async () => {
    const requests = scriptModel([
      { toolCall: { name: "run_subagent", arguments: { task: "Look", tier: "strong", tools: "files" } } },
      { toolCall: { name: "read_file", arguments: { path: "a.json" } } },
      { toolCall: { name: "read_file", arguments: { path: "b.json" } } },
      { content: "Done." },
    ]);
    // The cloud model's listing says it calls tools, so the child runs its passes on it.
    const models = async () => ({ success: true, models: [{ id: "big", contextLength: 32768, capabilities: ["tools"] }] });
    Object.assign((window as unknown as { draggy: object }).draggy, { providers: { models, list: async () => [] } });
    forgetModelInfo("@cloud-1/big");
    const host = makeHost();
    const asked: string[] = [];
    // Every pass writes 5 tokens; the limit is reached at 15, the parent's first pass and the child's two.
    host.host.passBudget = async (model, spent) => {
      asked.push(`${model} ${spent.map((metrics) => `${metrics.model}:${metrics.responseTokens}`).join(" ")}`);
      const total = spent.reduce((sum, metrics) => sum + metrics.responseTokens, 0);
      return total >= 15 ? "Budget reached: $10.00 of $10.00 daily limit spent." : null;
    };
    host.host.onChildMetrics = () => undefined;
    const settings = { ...SETTINGS, subagentModelStrong: "@cloud-1/big" } as AppSettings;
    await runAgentTurn({ model: MODEL, settings, environment: ENVIRONMENT, messages: [PARENT_QUESTION], compaction: null, signal: new AbortController().signal }, host.host);

    expect(requests).toHaveLength(4);
    expect(asked).toEqual([
      `@cloud-1/big ${MODEL}:5 @cloud-1/big:5`,
      `@cloud-1/big ${MODEL}:5 @cloud-1/big:10`,
      `${MODEL} ${MODEL}:5`,
    ]);
    const child = host.steps.find((step) => step.type === "subagent");
    expect(child?.subagent?.status).toBe("failed");
    expect(child?.subagent?.summary).toContain("Budget reached: $10.00 of $10.00 daily limit spent.");
  });

  it("says a child stopped during a tool call was stopped, not that it had no answer", async () => {
    const host = makeHost();
    const stopNow = async () => {
      stopSubagent(host.steps.find((step) => step.type === "subagent")?.id ?? "");
      return "TOOL RESULT (stop_probe): done";
    };
    registerTools([{ ...FILES_PROBE, name: "stop_probe", run: stopNow }]);
    scriptModel([
      { toolCall: { name: "run_subagent", arguments: { task: "Find the config file", tools: "files" } } },
      { toolCall: { name: "stop_probe", arguments: {} } },
      { content: "Carried on." },
    ]);
    await runAgentTurn(
      { model: MODEL, settings: SETTINGS, environment: ENVIRONMENT, messages: [PARENT_QUESTION], compaction: null, signal: new AbortController().signal },
      host.host,
    );
    const child = host.steps.find((step) => step.type === "subagent")?.subagent;
    expect(child).toMatchObject({ status: "stopped", summary: "The subagent was stopped." });
  });

  it("stops one child from its card while the parent turn carries on", async () => {
    let next = 0;
    let host: ReturnType<typeof makeHost> | null = null;
    const turns: Turn[] = [{ toolCall: { name: "run_subagent", arguments: { task: "Find the config file", tools: "files" } } }, { content: "unused" }, { content: "Carried on without it." }];
    scriptModel([]);
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      if (url !== "draggy-ai://chat") return new Response("{}", { status: 404 });
      const index = next++;
      if (index !== 1) return sse(turns[Math.min(index, turns.length - 1)]);
      // The child's request waits until its own signal fires, then the card's stop is pressed.
      const id = host?.steps.find((step) => step.type === "subagent")?.id ?? "";
      setTimeout(() => expect(stopSubagent(id)).toBe(true), 0);
      return new Promise<Response>((_resolve, reject) => {
        init?.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
      });
    }));
    host = makeHost();
    const parent = new AbortController();
    const result = await runAgentTurn(
      { model: MODEL, settings: SETTINGS, environment: ENVIRONMENT, messages: [PARENT_QUESTION], compaction: null, signal: parent.signal },
      host.host,
    );
    const child = host.steps.find((step) => step.type === "subagent");
    expect(child?.subagent?.status).toBe("stopped");
    expect(child?.subagent?.summary).toBe("The subagent was stopped.");
    expect(parent.signal.aborted).toBe(false);
    expect(result.aborted).toBeFalsy();
    expect(result.content).toContain("Carried on without it.");
  });

  it("answers a child's open approval with no when its card is stopped, and the next child still runs", async () => {
    const ran: string[] = [];
    registerShellAndExternalProbes(ran);
    const sibling: Turn = { toolCall: { name: "run_subagent", arguments: { task: "Look", label: "Look", tools: "files" } } };
    scriptModel([SHELL_CHILD, { toolCall: { name: "run_command", arguments: { command: "make build" } } }, sibling, { content: "Seen." }, { content: "Carried on without it." }]);
    const host = makeHost();
    host.host.requestApproval = async (request) => {
      if (request.tool === "run_subagent") return "once";
      const id = host.steps.find((step) => step.type === "subagent")?.id ?? "";
      setTimeout(() => stopSubagent(id), 0);
      return new Promise<never>(() => undefined);
    };
    const result = await runAgentTurn(
      { model: MODEL, settings: SETTINGS, environment: { ...ENVIRONMENT, hasFolder: true, canRunCommands: true, commandSandbox: "vm" }, messages: [PARENT_QUESTION], compaction: null, permission: ASK, signal: new AbortController().signal },
      host.host,
    );
    const [child, next] = host.steps.filter((step) => step.type === "subagent");
    expect(child?.subagent?.status).toBe("stopped");
    expect(child?.subagent?.steps?.find((step) => step.type === "approval")).toMatchObject({ answer: "no", isComplete: true });
    expect(next?.subagent).toMatchObject({ status: "done", summary: "Seen." });
    expect(ran).toEqual([]);
    expect(result.content).toContain("Carried on without it.");
  });

  it("dismisses a child's open question when its card is stopped", async () => {
    registerTools([
      {
        name: "ask_probe",
        group: "files",
        description: "Asks the user.",
        parameters: {},
        required: [],
        usage: "ask_probe()",
        annotations: { readOnly: true },
        run: async (_args, ctx) => {
          const question = { id: ctx.newId(), text: "Which one?", options: [], multiple: false };
          ctx.pushStep({ id: question.id, type: "question", content: "asked", isComplete: false, question });
          const reply = await ctx.askUser?.(question);
          ctx.patchStep(question.id, { reply: reply ?? "cancelled", isComplete: true });
          ctx.syncSteps();
          return "TOOL RESULT (ask_probe): done";
        },
      },
    ]);
    scriptModel([{ toolCall: { name: "run_subagent", arguments: { task: "Ask", tools: "files" } } }, { toolCall: { name: "ask_probe", arguments: {} } }, { content: "Carried on without it." }]);
    const host = makeHost();
    host.host.requestAnswer = () => {
      const id = host.steps.find((step) => step.type === "subagent")?.id ?? "";
      setTimeout(() => stopSubagent(id), 0);
      return new Promise<never>(() => undefined);
    };
    await runAgentTurn(
      { model: MODEL, settings: SETTINGS, environment: ENVIRONMENT, messages: [PARENT_QUESTION], compaction: null, signal: new AbortController().signal },
      host.host,
    );
    const child = host.steps.find((step) => step.type === "subagent");
    expect(child?.subagent?.status).toBe("stopped");
    expect(child?.subagent?.steps?.find((step) => step.type === "question")).toMatchObject({ reply: "cancelled", isComplete: true });
  });
});

describe("a child's own conversation", () => {
  const CALL: Turn = { toolCall: { name: "run_subagent", arguments: { task: "Find the config file", label: "Config", tools: "files" } } };

  /** Scripts the model like scriptModel, and runs `during` while model request number `at` is in flight. */
  function scriptWith(turns: Turn[], at: number, during: (stepId: string) => void, host: { steps: SearchStep[] }) {
    const requests = scriptModel(turns);
    const fetchMock = vi.mocked(globalThis.fetch);
    const original = fetchMock.getMockImplementation()!;
    let calls = 0;
    fetchMock.mockImplementation(async (url, init) => {
      if (url === "draggy-ai://chat" && calls++ === at) during(host.steps.find((step) => step.type === "subagent")?.id ?? "");
      return original(url as string, init);
    });
    return requests;
  }

  async function run(host: ReturnType<typeof makeHost>) {
    return runAgentTurn(
      { model: MODEL, settings: SETTINGS, environment: ENVIRONMENT, messages: [PARENT_QUESTION], compaction: null, signal: new AbortController().signal },
      host.host,
    );
  }

  it("keeps the child's whole answer and steps on its step while the parent gets only the capped summary", async () => {
    const whole = `${"The config lives in settings.json. ".repeat(150)}END-OF-ANSWER`;
    registerTools([{
      name: "peek_file",
      group: "files",
      description: "Reads one file.",
      parameters: { path: { type: "string", description: "The file." } },
      required: ["path"],
      usage: "peek_file(path)",
      annotations: { readOnlyHint: true },
      run: async (_args, context) => {
        context.pushStep({ id: "peek", type: "reading", content: "child-only-contents", isComplete: true });
        return "TOOL RESULT (peek_file): child-only-contents";
      },
    }]);
    const requests = scriptModel([
      CALL,
      { toolCall: { name: "peek_file", arguments: { path: "child-only-path.json" } } },
      { content: whole },
      { content: "It is settings.json." },
    ]);
    const host = makeHost();
    const result = await run(host);

    const step = host.steps.find((entry) => entry.type === "subagent")!;
    expect(step.subagent?.reply).toBe(whole);
    expect(step.subagent?.summary).toMatch(/\[summary cut\]$/);
    const [task, reply] = subagentMessages(step)!;
    expect(task).toMatchObject({ role: "user", content: "Find the config file" });
    expect(reply).toMatchObject({ role: "assistant", content: whole });
    expect(JSON.stringify(reply.steps)).toContain("child-only-contents");
    // A finished child's view shows no row still at work.
    expect(reply.steps?.filter((entry) => !entry.isComplete)).toEqual([]);

    // The parent's next request and a later turn over its saved reply hold the summary, not the child's work.
    const parentNext = JSON.stringify(requests[3].messages);
    expect(parentNext).toContain("The config lives in settings.json.");
    expect(parentNext).not.toContain("END-OF-ANSWER");
    expect(parentNext).not.toContain("child-only-contents");
    const laterRequests = scriptModel([{ content: "Still settings.json." }]);
    const saved: Message = { id: "a1", role: "assistant", content: result.content, textContent: result.textContent, steps: host.steps };
    await runAgentTurn(
      { model: MODEL, settings: SETTINGS, environment: ENVIRONMENT, messages: [PARENT_QUESTION, saved, { id: "u2", role: "user", content: "Sure?" }], compaction: null, signal: new AbortController().signal },
      makeHost().host,
    );
    const later = JSON.stringify(laterRequests[0].messages);
    expect(later).toContain("Sure?");
    expect(later).not.toContain("END-OF-ANSWER");
    expect(later).not.toContain("child-only-contents");
  });

  it("hands a message sent to a running child to that child as a user message after its current pass", async () => {
    const host = makeHost();
    let sent = false;
    const requests = scriptWith(
      [CALL, { toolCall: { name: "read_file", arguments: { path: "settings.json" } } }, { content: "Checked both." }, { content: "Done." }],
      1,
      (stepId) => {
        sent = messageSubagent(stepId, "Also check the .env file");
        expect(pendingSubagentMessages(stepId)).toEqual(["Also check the .env file"]);
      },
      host,
    );
    await run(host);

    expect(sent).toBe(true);
    const childNext = requests[2].messages;
    expect(childNext.at(-1)).toMatchObject({ role: "user", content: expect.stringMatching(/^Also check the \.env file/) });
    expect(JSON.stringify(requests[1].messages)).not.toContain(".env file");
    const step = host.steps.find((entry) => entry.type === "subagent")!;
    expect(step.subagent?.steps.find((entry) => entry.type === "steer")?.content).toBe("Also check the .env file");
    expect(pendingSubagentMessages(step.id)).toEqual([]);
    // The parent never sees the note.
    expect(JSON.stringify(requests[3].messages)).not.toContain(".env file");
  });

  it("answers a message sent during the child's last pass in one more child turn", async () => {
    const host = makeHost();
    const requests = scriptWith(
      [CALL, { content: "First answer." }, { content: "Second answer." }, { content: "Done." }],
      1,
      (stepId) => expect(messageSubagent(stepId, "And the tests?")).toBe(true),
      host,
    );
    await run(host);

    // The loop adds a time note to user messages, so those are matched by their start.
    const followUp = requests[2].messages.map(({ role, content }) => ({ role, content }));
    expect(followUp.slice(-3)).toEqual([
      { role: "user", content: expect.stringMatching(/^Find the config file/) },
      { role: "assistant", content: "First answer." },
      { role: "user", content: expect.stringMatching(/^And the tests\?/) },
    ]);
    const step = host.steps.find((entry) => entry.type === "subagent")!;
    expect(step.subagent?.summary).toBe("Second answer.");
    expect(step.subagent?.steps.map((entry) => [entry.type, entry.content])).toEqual(
      expect.arrayContaining([["text", "First answer."], ["steer", "And the tests?"]]),
    );
    expect(JSON.stringify(requests[3].messages)).toContain("Second answer.");
    expect(JSON.stringify(requests[3].messages)).not.toContain("First answer.");
  });

  it("carries the child's work from its first pass into the turn that answers a late message", async () => {
    registerTools([{
      name: "probe_file",
      group: "files",
      description: "Reads one file.",
      parameters: { path: { type: "string", description: "The file." } },
      required: ["path"],
      usage: "probe_file(path)",
      annotations: { readOnlyHint: true },
      run: async (_args, context) => {
        context.pushStep({ id: "probe", type: "reading", content: "probe-step-contents", isComplete: true });
        return "TOOL RESULT (probe_file): read";
      },
    }]);
    const host = makeHost();
    const requests = scriptWith(
      [CALL, { toolCall: { name: "probe_file", arguments: { path: "a.json" } } }, { content: "First answer." }, { content: "Second answer." }, { content: "Done." }],
      2,
      (stepId) => expect(messageSubagent(stepId, "And the tests?")).toBe(true),
      host,
    );
    await run(host);

    const followUp = JSON.stringify(requests[3].messages);
    expect(followUp).toContain("And the tests?");
    expect(followUp).toContain("probe-step-contents");
  });

  it("does not answer a late message once the budget is spent, and says so", async () => {
    const host = makeHost();
    let checks = 0;
    host.host.checkBudget = async () => (checks++ === 0 ? null : "The daily budget is spent.");
    const requests = scriptWith(
      [CALL, { content: "First answer." }, { content: "Done." }],
      1,
      (stepId) => expect(messageSubagent(stepId, "And the tests?")).toBe(true),
      host,
    );
    await run(host);

    expect(requests).toHaveLength(3);
    expect(checks).toBe(2);
    const step = host.steps.find((entry) => entry.type === "subagent")!;
    expect(step.subagent?.summary).toMatch(/^First answer\.\n\nThe daily budget is spent\./);
    expect(step.subagent?.steps.find((entry) => entry.type === "steer")?.content).toBe("And the tests?");
    expect(JSON.stringify(requests[2].messages)).toContain("The daily budget is spent.");
  });

  it("counts unsaved spend before it answers a late message", async () => {
    const host = makeHost();
    host.host.passBudget = async (_model, spent) => (spent.reduce((sum, metrics) => sum + metrics.responseTokens, 0) >= 10 ? "The daily budget is spent." : null);
    const requests = scriptWith(
      [CALL, { content: "First answer." }, { content: "Done." }],
      1,
      (stepId) => expect(messageSubagent(stepId, "And the tests?")).toBe(true),
      host,
    );
    await run(host);

    const step = host.steps.find((entry) => entry.type === "subagent")!;
    expect(step.subagent?.summary).toContain("The daily budget is spent.");
    expect(requests.map((request) => JSON.stringify(request.messages)).filter((sent) => sent.includes("First answer.") && sent.includes("And the tests?") && !sent.includes("budget"))).toEqual([]);
  });

  it("takes no message once the child has ended", async () => {
    scriptModel([CALL, { content: "Found." }, { content: "Done." }]);
    const host = makeHost();
    await run(host);
    const step = host.steps.find((entry) => entry.type === "subagent")!;
    expect(messageSubagent(step.id, "Too late")).toBe(false);
    expect(pendingSubagentMessages(step.id)).toEqual([]);
  });
});

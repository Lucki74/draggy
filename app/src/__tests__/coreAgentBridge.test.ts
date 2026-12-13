// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentHost, AgentRequest, AgentResult } from "../agent/agentLoop";
import type { CoreEventBody, CoreTurnResult } from "../agent/coreBridge";
import type { Grant } from "../agent/permissions";
import type { TaskHost } from "../agent/taskManager";
import type { AppSettings, ChatSession, MessageVersion } from "../types";
import { defaultSettings, loadSettings } from "../app/settings";
import { SETTINGS_KEY } from "../storage";
import { clearFakeDraggyApi, installFakeDraggyApi, type FakeApi } from "./helpers/draggyApi";

/** A turn can run in the app's Rust loop behind the hidden `agentRuntime` switch. Its events must leave the chat as
 * the renderer's own loop would, and the user's answers and stops must reach the Rust turn. */

const web = vi.hoisted(() => [] as { request: AgentRequest; host: AgentHost; resolve: (result: AgentResult) => void }[]);

vi.mock("../agent/agentLoop", () => ({
  KEEP_ALIVE: "30m",
  runAgentTurn: (request: AgentRequest, host: AgentHost) =>
    new Promise<AgentResult>((resolve) => {
      web.push({ request, host, resolve });
    }),
}));

vi.mock("../llama", async (original) => ({
  ...(await original<typeof import("../llama")>()),
  getModelInfo: async () => ({ contextLength: 32768, capabilities: ["tools", "thinking"], parameterCount: null, quantization: null }),
}));

const { createTaskManager } = await import("../agent/taskManager");

const RUNTIME_SETTINGS = { customInstructions: [], effort: "medium", allowMaxInChat: true, webMode: "off" };

function createHost(agentRuntime?: AppSettings["agentRuntime"]) {
  const sessions = new Map<string, ChatSession>();
  const granted: Grant[] = [];
  const settings = { ...RUNTIME_SETTINGS, agentRuntime } as unknown as AppSettings;
  const host: TaskHost = {
    getModel: () => "qwen3:8b",
    getSettings: () => settings,
    getEnvironment: () => ({ webMode: "off", codeExecution: false, libraryReady: false }),
    getWorkspaceId: () => "default",
    getPermission: () => ({ mode: "ask" as const, grants: [] }),
    onGrant: (grant) => granted.push(grant),
    getSession: (chatId) => sessions.get(chatId),
    addSession: (session) => sessions.set(session.id, session),
    updateSession: (chatId, updater) => {
      const session = sessions.get(chatId);
      if (session) sessions.set(chatId, updater(session));
    },
    patchActiveMessage: (chatId, patch: Partial<MessageVersion>) => {
      const session = sessions.get(chatId);
      if (!session || session.messages.length === 0) return;
      const messages = session.messages.slice();
      messages[messages.length - 1] = { ...messages[messages.length - 1], ...patch };
      sessions.set(chatId, { ...session, messages });
    },
    t: (key) => key,
  };
  sessions.set("chat-1", { id: "chat-1", title: "chat-1", messages: [], updatedAt: 0, isGenerating: false });
  return { sessions, granted, host, manager: createTaskManager(host) };
}

const step = { id: "s1", type: "thinking" as const, content: "Looking", isComplete: true };
const metrics = {
  promptTokens: 120,
  responseTokens: 8,
  promptMs: 40,
  responseMs: 80,
  loadMs: 0,
  totalMs: 120,
  tokensPerSecond: 100,
  timeToFirstTokenMs: 45,
  contextWindow: 32768,
  model: "qwen3:8b",
  gpuPercent: null,
};

/** A turn as `events.rs` streams it, in the order the loop sends it. */
const SCRIPT: CoreEventBody[] = [
  { type: "live", live: { responseTokens: 2, tokensPerSecond: 50, contextTokens: 130, contextExact: false, contextWindow: 32768 } },
  { type: "patch", content: "Hel", textContent: "Hel", steps: [step] },
  { type: "steps", steps: [step, { id: "s2", type: "tool_call", content: "read_file", isComplete: false }] },
  { type: "plan", items: [{ id: "p1", text: "Read the file", status: "doing" }] },
  { type: "grant", tool: "write_file", target: null },
  { type: "outOfContext", value: false },
  { type: "metrics", metrics },
  { type: "patch", content: "Hello", textContent: "Hello", steps: [step] },
];

const RESULT: CoreTurnResult = {
  content: "Hello",
  textContent: "Hello",
  steps: [step],
  metrics,
  outOfContext: false,
  loops: 1,
  exhausted: false,
  aborted: false,
  toolCalls: { read_file: 1 },
  providerState: null,
  toolResults: [],
  outOfContextInfo: null,
};

let fake: FakeApi;

beforeEach(() => {
  web.length = 0;
  fake = installFakeDraggyApi();
});

afterEach(() => {
  clearFakeDraggyApi();
  localStorage.clear();
});

/** Waits for the bridge to start its Rust run and returns a sender of that run's events. */
async function coreRun() {
  await vi.waitFor(() => expect(fake.agentCalls.some((call) => call.channel === "run")).toBe(true));
  const payload = fake.agentCalls.find((call) => call.channel === "run")!.payload;
  const runId = String(payload.runId);
  return { payload, runId, emit: (body: CoreEventBody) => fake.agentEvents.emit({ runId, chatId: "chat-1", ...body }) };
}

/** What a finished turn leaves in the chat, without the ids and times each run makes up. */
function outcome(sessions: Map<string, ChatSession>, granted: Grant[]) {
  const session = sessions.get("chat-1")!;
  const reply = session.messages[session.messages.length - 1];
  return {
    isGenerating: session.isGenerating,
    isOutOfContext: session.isOutOfContext,
    plan: session.plan,
    granted,
    reply: { role: reply.role, content: reply.content, textContent: reply.textContent, steps: reply.steps, metrics: reply.metrics },
  };
}

describe("the app's agent loop behind agentRuntime", () => {
  it("leaves the chat as the web loop does for the same turn", async () => {
    const viaWeb = createHost("web");
    viaWeb.manager.send("chat-1", "hi");
    await vi.waitFor(() => expect(web).toHaveLength(1));
    const callbacks = web[0].host;
    for (const event of SCRIPT) {
      if (event.type === "live") callbacks.onLive?.(event.live);
      if (event.type === "patch") callbacks.onPatch({ content: event.content, textContent: event.textContent, steps: event.steps });
      if (event.type === "steps") callbacks.onSteps(event.steps);
      if (event.type === "plan") callbacks.onPlan?.(event.items);
      if (event.type === "grant") callbacks.onGrant?.({ tool: event.tool });
      if (event.type === "outOfContext") callbacks.onOutOfContext(event.value);
      if (event.type === "metrics") callbacks.onMetrics?.(event.metrics);
    }
    web[0].resolve({ ...RESULT, providerState: undefined } as AgentResult);
    await vi.waitFor(() => expect(viaWeb.sessions.get("chat-1")?.isGenerating).toBe(false));

    const viaCore = createHost("core");
    viaCore.manager.send("chat-1", "hi");
    const { emit } = await coreRun();
    for (const event of SCRIPT) emit(event);
    emit({ type: "done", result: RESULT });
    await vi.waitFor(() => expect(viaCore.sessions.get("chat-1")?.isGenerating).toBe(false));

    expect(web).toHaveLength(1);
    expect(outcome(viaCore.sessions, viaCore.granted)).toEqual(outcome(viaWeb.sessions, viaWeb.granted));
    expect(outcome(viaCore.sessions, viaCore.granted).reply.textContent).toBe("Hello");
    expect(viaCore.granted).toEqual([{ tool: "write_file" }]);
  });

  it("sends the turn with the probed model, the chat's plan and the user's words", async () => {
    const { manager } = createHost("core");
    manager.send("chat-1", "hi");
    const { payload } = await coreRun();
    expect(payload).toMatchObject({
      chatId: "chat-1",
      model: "qwen3:8b",
      profile: { toolAccess: "native", probed: true, hasThinking: true, loopLimit: null, maxContext: 32768 },
      settings: { effort: "medium", webMode: "off" },
      permission: { mode: "ask" },
      isContinuation: false,
    });
    expect((payload.messages as { content: string }[]).at(-1)?.content).toBe("hi");
    expect((payload.strings as Record<string, string>).approvalNeeded).toBe("approvalNeeded");
    expect(payload.errorPage).toBe("https://docs.draggy.org/error");
  });

  it("answers an approval, a question and a research plan back to the Rust turn", async () => {
    const { manager } = createHost("core");
    manager.send("chat-1", "hi");
    const { emit } = await coreRun();
    const answered = (channel: string) => fake.agentCalls.filter((call) => call.channel === channel).map((call) => call.payload);

    emit({ type: "approval", id: "a1", tool: "write_file", target: "/work/a.txt", reason: "It edits a file." });
    manager.answerApproval("a1", "once");
    await vi.waitFor(() => expect(answered("approve")).toEqual([{ approvalId: "a1", kind: "tool", answer: "once" }]));

    emit({ type: "question", id: "q1", question: { id: "q1", text: "Which?", options: ["A", "B"], multiple: false } });
    manager.answerQuestion("q1", { choices: ["B"], text: "" });
    await vi.waitFor(() => expect(answered("answer")).toEqual([{ questionId: "q1", reply: { choices: ["B"], text: "" } }]));

    const drafted = { question: "Which is faster?", subQuestions: ["A", "B"], depth: "quick" as const, sources: ["web" as const] };
    emit({ type: "researchPlan", id: "p1", plan: drafted });
    const edited = { ...drafted, subQuestions: ["A only"] };
    manager.answerQuestion("p1", { choices: ["approve"], text: JSON.stringify(edited) });
    await vi.waitFor(() => expect(answered("approve")).toHaveLength(2));
    expect(answered("approve")[1]).toMatchObject({ approvalId: "p1", kind: "research", plan: { question: "Which is faster?", subQuestions: ["A only"] } });

    emit({ type: "researchPlan", id: "p2", plan: drafted });
    manager.answerQuestion("p2", null);
    await vi.waitFor(() => expect(answered("approve")[2]).toEqual({ approvalId: "p2", kind: "research", plan: null }));

    emit({ type: "done", result: RESULT });
  });

  it("reads where commands run for the Rust turn, after a setup it waits on or starts, and passes the card's setup on", async () => {
    const { manager, host } = createHost("core");
    // The first read is the turn's own, before it starts.
    const places: string[] = ["notSetUp", "notSetUp", "settingUp", "vm"];
    const done: string[] = [];
    host.commandPlace = async () => places.shift() as never;
    host.sandboxSettled = async () => void done.push("settled");
    host.setUpSandbox = async () => void done.push("setUp");
    manager.send("chat-1", "hi");
    const { emit } = await coreRun();
    const answered = () => fake.agentCalls.filter((call) => call.channel === "sandbox").map((call) => call.payload);

    emit({ type: "sandbox", id: "x1", ask: "place" });
    await vi.waitFor(() => expect(answered()).toEqual([{ requestId: "x1", place: "notSetUp" }]));
    emit({ type: "approval", id: "a1", tool: "request_outside_sandbox", target: "npm test", reason: "No sandbox." });
    manager.answerApproval("a1", "sandbox");
    await vi.waitFor(() => expect(fake.agentCalls.find((call) => call.channel === "approve")?.payload).toEqual({ approvalId: "a1", kind: "tool", answer: "sandbox" }));
    emit({ type: "sandbox", id: "x2", ask: "setUp" });
    await vi.waitFor(() => expect(answered()).toHaveLength(2));
    emit({ type: "sandbox", id: "x3", ask: "settled" });
    await vi.waitFor(() => expect(answered()).toHaveLength(3));
    expect(done).toEqual(["setUp", "settled"]);
    expect(answered().slice(1)).toEqual([
      { requestId: "x2", place: "settingUp" },
      { requestId: "x3", place: "vm" },
    ]);
    emit({ type: "done", result: RESULT });
  });

  it("answers a sandbox read that failed as no answer, so the Rust turn does not wait out its limit", async () => {
    const { manager, host } = createHost("core");
    host.sandboxSettled = async () => {
      throw new Error("setup state unreadable");
    };
    manager.send("chat-1", "hi");
    const { emit } = await coreRun();

    emit({ type: "sandbox", id: "x1", ask: "settled" });
    await vi.waitFor(() =>
      expect(fake.agentCalls.filter((call) => call.channel === "sandbox").map((call) => call.payload)).toEqual([
        { requestId: "x1", place: null, failed: true },
      ]),
    );
    emit({ type: "done", result: RESULT });
  });

  it("stops the Rust turn when the user stops the chat", async () => {
    const { manager, sessions } = createHost("core");
    manager.send("chat-1", "hi");
    const { runId, emit } = await coreRun();
    emit({ type: "approval", id: "a2", tool: "run_command", target: null, reason: "It runs a command." });
    manager.stop("chat-1");
    await vi.waitFor(() =>
      expect(fake.agentCalls.filter((call) => call.channel === "abort").map((call) => call.payload)).toEqual([{ runId, chatId: "chat-1" }]),
    );
    // The waiting approval is refused, as a stop refuses it in the web loop.
    await vi.waitFor(() => expect(fake.agentCalls.find((call) => call.channel === "approve")?.payload).toMatchObject({ approvalId: "a2", answer: "no" }));
    emit({ type: "done", result: { ...RESULT, aborted: true } });
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));
  });

  it("does not retry a failed Rust turn, which already retried quietly", async () => {
    const { manager, sessions } = createHost("core");
    manager.send("chat-1", "hi");
    const { emit } = await coreRun();
    emit({ type: "failed", message: "fetch failed" });
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));
    expect(fake.agentCalls.filter((call) => call.channel === "run")).toHaveLength(1);
  });

  it("shows why a turn could not start", async () => {
    fake.agentStart = { success: false, error: "A turn is already running for chat chat-1." };
    const { manager, sessions } = createHost("core");
    manager.send("chat-1", "hi");
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));
    expect(JSON.stringify(sessions.get("chat-1")?.messages)).toContain("A turn is already running");
  });

  it("waits for the event subscription to be ready before starting the Rust turn", async () => {
    let releaseReady!: () => void;
    const ready = new Promise<void>((resolve) => {
      releaseReady = resolve;
    });
    const originalOnEvent = window.draggy!.agent!.onEvent;
    window.draggy!.agent!.onEvent = (callback) => Object.assign(originalOnEvent(callback), { ready });
    const { manager } = createHost("core");
    manager.send("chat-1", "hi");
    await Promise.resolve();
    await Promise.resolve();
    expect(fake.agentCalls.filter((call) => call.channel === "run")).toHaveLength(0);
    releaseReady();
    const { emit } = await coreRun();
    emit({ type: "done", result: RESULT });
  });

  it("keeps the web loop by default and for a file-defined agent", async () => {
    const plain = createHost(undefined);
    plain.manager.send("chat-1", "hi");
    await vi.waitFor(() => expect(web).toHaveLength(1));
    const agent = createHost("core");
    agent.manager.send("chat-1", "hi", undefined, undefined, { id: "reviewer", tools: ["read_file"], permissions: "ask", errors: [] });
    await vi.waitFor(() => expect(web).toHaveLength(2));
    expect(fake.agentCalls).toEqual([]);
  });
});

describe("the agentRuntime setting", () => {
  it("starts on web, keeps core and puts anything else back to web", () => {
    expect(defaultSettings.agentRuntime).toBe("web");
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ agentRuntime: "core" }));
    expect(loadSettings().agentRuntime).toBe("core");
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ agentRuntime: "rust" }));
    expect(loadSettings().agentRuntime).toBe("web");
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ language: "fr" }));
    expect(loadSettings().agentRuntime).toBe("web");
  });

  it("is not on the Settings page", () => {
    const pages = import.meta.glob("../settings/**/*.{ts,tsx}", { query: "?raw", import: "default", eager: true });
    expect(Object.keys(pages).length).toBeGreaterThan(0);
    for (const [file, source] of Object.entries(pages)) expect(String(source), file).not.toContain("agentRuntime");
  });
});

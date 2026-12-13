// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { StrictMode } from "react";
import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import type { CoreAgentEvent, CoreEventBody } from "../agent/coreBridge";
import type { CoreTaskCommand } from "../agent/coreTasks";
import type { CoreSessionWriter } from "../agent/coreTaskManager";
import type { TaskHost, TaskManager } from "../agent/taskManager";
import { ComposerQueueContext, type ComposerQueue } from "../chat/Composer";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";
import { defaultSettings, loadSettings } from "../app/settings";
import { SETTINGS_KEY } from "../storage";
import type { ChatSession, ChatStateEvent } from "../types";
import { withChildCosts } from "../stats/pricing";
import { clearFakeDraggyApi, installFakeDraggyApi, type FakeApi } from "./helpers/draggyApi";

/** Under the hidden "core" runtime the Rust task manager owns every chat the window drives. The window forwards each
 * call, shows what Rust writes without saving it, and answers what a turn asks of it. */

const web = vi.hoisted(() => ({ turns: 0 }));

vi.mock("../agent/agentLoop", async (original) => ({
  ...(await original<typeof import("../agent/agentLoop")>()),
  runAgentTurn: () => {
    web.turns++;
    return new Promise(() => {});
  },
}));

const ladder = vi.hoisted(() => ({ grown: [] as unknown[][] }));

vi.mock("../llama", async (original) => ({
  ...(await original<typeof import("../llama")>()),
  nextContextSize: (model: string, max: number | null, from: number) => (model === "@local/a" && from < 16384 ? 16384 : null),
  growContext: (...args: unknown[]) => {
    ladder.grown.push(args);
    return 16384;
  },
}));

vi.mock("../agent/coreSetup", () => ({
  turnSetup: async (input: { model: string; workspaceId: string; unattended: boolean }) => ({
    model: input.model,
    workspaceId: input.workspaceId,
    unattended: input.unattended,
  }),
}));

const { createCoreTaskManager } = await import("../agent/coreTaskManager");
const { useAgentRuns } = await import("../app/useAgentRuns");
const { useSessions } = await import("../app/useSessions");

let fake: FakeApi;
const stops: (() => void)[] = [];

beforeEach(() => {
  fake = installFakeDraggyApi();
  localStorage.clear();
});

afterEach(() => {
  for (const stop of stops.splice(0)) stop();
  cleanup();
  clearFakeDraggyApi();
});

function session(id: string, extra: Partial<ChatSession> = {}): ChatSession {
  return { id, title: id, messages: [], updatedAt: 0, isGenerating: false, ...extra };
}

function createHost(overrides: Partial<TaskHost> = {}) {
  const sessions = new Map<string, ChatSession>([["chat-1", session("chat-1")]]);
  const host: TaskHost = {
    getModel: () => "qwen3:8b",
    getSettings: () => defaultSettings,
    getEnvironment: () => ({ webMode: "off", codeExecution: false, libraryReady: false }),
    getWorkspaceId: () => "default",
    getPermission: () => ({ mode: "ask" as const, grants: [] }),
    onGrant: vi.fn(),
    onFinished: vi.fn(),
    onIdle: vi.fn(),
    getSession: (chatId) => sessions.get(chatId),
    addSession: vi.fn(),
    updateSession: vi.fn(),
    patchActiveMessage: vi.fn(),
    t: (key) => key,
    ...overrides,
  };
  return { host, sessions };
}

function writer(): CoreSessionWriter & { stored: ChatStateEvent[]; patches: CoreAgentEvent[] } {
  const stored: ChatStateEvent[] = [];
  const patches: CoreAgentEvent[] = [];
  return { stored, patches, applyStored: (event) => stored.push(event), applyTurnPatch: (event) => patches.push(event), onSaveFailed: vi.fn(), onNotRead: vi.fn() };
}

const tasks = () => fake.agentCalls.filter((call) => call.channel === "task").map((call) => call.payload as unknown as CoreTaskCommand);
const commands = (type: CoreTaskCommand["type"]) => tasks().filter((command) => command.type === type);
const replies = () => fake.agentCalls.filter((call) => call.channel === "hostReply").map((call) => call.payload);

async function started(overrides: Partial<TaskHost> = {}) {
  const { host, sessions } = createHost(overrides);
  const store = writer();
  const manager = createCoreTaskManager(host, store);
  stops.push(manager.start?.() ?? (() => {}));
  manager.configure(host);
  await vi.waitFor(() => expect(commands("attach")).toHaveLength(1));
  return { manager, host, sessions, store };
}

describe("createCoreTaskManager", () => {
  it("attaches, sends the view, and forwards each call once with its fields", async () => {
    const { manager } = await started();
    expect(commands("configure")[0]).toMatchObject({
      view: { model: "qwen3:8b", workspaceId: "default", permissionMode: "ask", strings: { messageQueued: "messageQueued", errorFallback: "errorFallback" } },
    });
    const agent = { id: "reviewer", tools: ["read_file"], permissions: "ask" as const, errors: [] };
    const calls: [() => unknown, Record<string, unknown>][] = [
      [() => manager.send("chat-1", "Hello there", undefined, "/review Hello", agent), { type: "send", chatId: "chat-1", content: "Hello there", typedText: "/review Hello", agent, title: "/review Hello" }],
      [() => manager.sendNow("chat-1", "Now"), { type: "sendNow", chatId: "chat-1", content: "Now" }],
      [() => manager.enqueue("chat-1", "Later", []), { type: "enqueue", chatId: "chat-1", content: "Later", attachments: [] }],
      [() => manager.steer("chat-1", "Note"), { type: "steer", chatId: "chat-1", content: "Note" }],
      [() => manager.editQueued("chat-1", "q1", "Edited"), { type: "editQueued", chatId: "chat-1", id: "q1", content: "Edited" }],
      [() => manager.removeQueued("chat-1", "q1"), { type: "removeQueued", chatId: "chat-1", id: "q1" }],
      [() => manager.moveQueued("chat-1", "q1", -1), { type: "moveQueued", chatId: "chat-1", id: "q1", offset: -1 }],
      [() => manager.sendQueuedNow("chat-1", "q1"), { type: "sendQueuedNow", chatId: "chat-1", id: "q1" }],
      [() => manager.stop("chat-1"), { type: "stop", chatId: "chat-1" }],
      [() => manager.forget("chat-1"), { type: "forget", chatId: "chat-1" }],
      [() => manager.stopAll(), { type: "stopAll" }],
      [() => manager.regenerate("chat-1", 3), { type: "regenerate", chatId: "chat-1", index: 3 }],
      [() => manager.editMessage("chat-1", 0, "Reworded"), { type: "editMessage", chatId: "chat-1", index: 0, content: "Reworded" }],
      [() => manager.rewindTo("chat-1", 2), { type: "rewindTo", chatId: "chat-1", index: 2 }],
      [() => manager.switchVersion("chat-1", 1, 0), { type: "switchVersion", chatId: "chat-1", index: 1, version: 0 }],
      [() => manager.continueGeneration("chat-1"), { type: "continue", chatId: "chat-1" }],
      [() => manager.dismissOutOfContext("chat-1"), { type: "dismissOutOfContext", chatId: "chat-1" }],
      [() => manager.resumeResearch("chat-1", "r1", "Go on"), { type: "resumeResearch", chatId: "chat-1", runId: "r1", content: "Go on" }],
      [() => manager.compact("chat-1"), { type: "compact", chatId: "chat-1" }],
      [() => manager.appendMessage?.("chat-1", { id: "m1", role: "user", content: "Spoken" }, "Spoken"), { type: "append", chatId: "chat-1", title: "Spoken" }],
      [
        () => manager.setChatContext("chat-2", { workspaceId: "w2", model: "@cloud/a", permission: { mode: "plan", grants: [] }, unattended: true, endsWithTurn: true }),
        { type: "chatContext", chatId: "chat-2", context: { workspaceId: "w2", model: "@cloud/a", permissionMode: "plan", unattended: true, endsWithTurn: true } },
      ],
    ];
    for (const [act, expected] of calls) {
      const before = tasks().length;
      act();
      await vi.waitFor(() => expect(tasks().length).toBe(before + 1));
      expect(tasks().at(-1)).toMatchObject(expected);
    }
    expect(manager.unsteer("chat-1", 0)).toBe(false);
    expect(commands("unsteer")).toEqual([]);
  });

  it("answers editMessage and rewindTo now: refused while the chat runs or waits in the engine line", async () => {
    const { manager, sessions } = await started();
    act(() => fake.agentTasks.emit({ type: "running", chats: ["chat-1"] }));
    expect(manager.isRunning("chat-1")).toBe(true);
    expect(await manager.editMessage("chat-1", 0, "x")).toBe(false);
    expect(await manager.rewindTo("chat-1", 0)).toBe(false);
    act(() => fake.agentTasks.emit({ type: "running", chats: [] }));
    sessions.set("chat-1", session("chat-1", { isGenerating: true }));
    expect(await manager.editMessage("chat-1", 0, "x")).toBe(false);
    sessions.set("chat-1", session("chat-1"));
    fake.taskValue = (command) => command.type === "rewindTo";
    expect(await manager.rewindTo("chat-1", 0)).toBe(true);
    expect(commands("editMessage")).toEqual([]);
  });

  it("says a history change did not happen when Rust refuses it, as the web runtime says it", async () => {
    const { manager } = await started();
    // A queued turn started in Rust between the window's look and Rust's: the window's mirror still says idle.
    fake.taskValue = () => false;
    expect(await manager.rewindTo("chat-1", 0)).toBe(false);
    expect(await manager.editMessage("chat-1", 0, "Reworded")).toBe(false);
    expect(commands("rewindTo")).toHaveLength(1);
    expect(commands("editMessage")).toHaveLength(1);
  });

  it("keeps the queue and the unread notes Rust sends, and takes a note back from that mirror", async () => {
    const { manager, store } = await started();
    const queues = manager.queues();
    act(() => fake.chatState.emit({ chatId: "chat-1", revision: 3, queue: [{ id: "q1", content: "Later" }], steers: ["Use 9090"] }));
    expect(manager.queues()).not.toBe(queues);
    expect(manager.queues()["chat-1"]).toEqual([{ id: "q1", content: "Later" }]);
    expect(manager.pendingSteers()["chat-1"]).toEqual(["Use 9090"]);
    expect(store.stored.map((event) => event.revision)).toEqual([3]);
    expect(manager.unsteer("chat-1", 0)).toBe(true);
    expect(manager.pendingSteers()["chat-1"]).toBeUndefined();
    await vi.waitFor(() => expect(commands("unsteer")).toEqual([{ type: "unsteer", chatId: "chat-1", note: "Use 9090" }]));
  });

  it("takes a note back by its words, so a note the turn read meanwhile cannot shift it", async () => {
    const { manager } = await started();
    act(() => fake.chatState.emit({ chatId: "chat-1", revision: 1, steers: ["first", "second"] }));
    // Rust's turn read "first" while the window still shows both; the person takes back "second", at index 1.
    expect(manager.unsteer("chat-1", 1)).toBe(true);
    await vi.waitFor(() => expect(commands("unsteer")).toEqual([{ type: "unsteer", chatId: "chat-1", note: "second" }]));
  });

  it("answers a setup request with the setup, and a budget stop as refused", async () => {
    let budget: string | null = null;
    const turnStart = vi.fn();
    await started({ checkBudget: async () => budget, onTurnStart: turnStart });
    const ask = (requestId: string, overBudget: boolean) =>
      act(() => fake.agentTasks.emit({ type: "setupRequest", requestId, chatId: "chat-1", model: "@cloud/a", isRetry: false, isContinuation: false, overBudget, hasContext: false, measuredKey: "" }));
    ask("s1", false);
    await vi.waitFor(() => expect(replies()).toHaveLength(1));
    expect(replies()[0]).toEqual({ requestId: "s1", value: { model: "@cloud/a", workspaceId: "default", unattended: false } });
    expect(turnStart).toHaveBeenCalledTimes(1);
    budget = "The monthly budget is spent.";
    ask("s2", false);
    await vi.waitFor(() => expect(replies()).toHaveLength(2));
    expect(replies()[1]).toEqual({ requestId: "s2", value: { refused: "The monthly budget is spent." } });
    // Retry on a reply the budget stopped goes over it once.
    ask("s3", true);
    await vi.waitFor(() => expect(replies()).toHaveLength(3));
    expect(replies()[2]).toMatchObject({ requestId: "s3", value: { model: "@cloud/a" } });
  });

  it("refuses the setup of a chat Rust keeps a context for when the window lost it, instead of using the screen's", async () => {
    const turnStart = vi.fn();
    const { manager } = await started({ onTurnStart: turnStart, getPermission: () => ({ mode: "auto" as const, grants: [] }) });
    const ask = (requestId: string) =>
      act(() => fake.agentTasks.emit({ type: "setupRequest", requestId, chatId: "chat-1", model: "@cloud/a", isRetry: false, isContinuation: true, overBudget: false, hasContext: true, measuredKey: "" }));
    // After a reload: Rust still holds the compare column's plan-mode context, the window does not.
    ask("s1");
    await vi.waitFor(() => expect(replies()).toHaveLength(1));
    expect(replies()[0]).toEqual({ requestId: "s1", error: "chatContextLost" });
    expect(turnStart).not.toHaveBeenCalled();
    // Once the window holds the context again, the setup goes ahead with it.
    manager.setChatContext("chat-1", { permission: { mode: "plan", grants: [] } });
    ask("s2");
    await vi.waitFor(() => expect(replies()).toHaveLength(2));
    expect(replies()[1]).toMatchObject({ requestId: "s2", value: { model: "@cloud/a" } });
  });

  it("answers how far a cut reply can grow, and grows the window before a continuation's setup", async () => {
    await started();
    const cut = { loaded: 8192, modelMax: 32768, used: 9000, canGrow: true };
    act(() => fake.agentTasks.emit({ type: "windowRequest", requestId: "w1", model: "@local/a", cut }));
    act(() => fake.agentTasks.emit({ type: "windowRequest", requestId: "w2", model: "@cloud/a", cut }));
    await vi.waitFor(() => expect(replies()).toHaveLength(2));
    expect(replies()).toEqual([
      { requestId: "w1", value: 16384 },
      { requestId: "w2", value: null },
    ]);
    act(() =>
      fake.agentTasks.emit({ type: "setupRequest", requestId: "s1", chatId: "chat-1", model: "@local/a", isRetry: false, isContinuation: true, overBudget: false, hasContext: false, growFrom: cut, measuredKey: "" }),
    );
    await vi.waitFor(() => expect(replies()).toHaveLength(3));
    expect(ladder.grown).toEqual([["@local/a", 32768, 8192]]);
  });

  it("answers a fold request with nothing when there is no chat or model to fold", async () => {
    await started({ getModel: () => null });
    act(() => fake.agentTasks.emit({ type: "foldRequest", requestId: "f1", chatId: "chat-1", manual: true }));
    await vi.waitFor(() => expect(replies()).toEqual([{ requestId: "f1", value: null }]));
    expect(commands("foldStarted")).toEqual([]);
  });

  it("tells the window a turn ended: finished only when not stopped, idle when nothing runs or waits", async () => {
    const { manager, host } = await started();
    const onEnded = vi.fn();
    manager.setChatContext("chat-1", { onEnded });
    act(() => fake.agentTasks.emit({ type: "ended", chatId: "chat-1", aborted: true, failed: false, idle: false }));
    expect(host.onFinished).not.toHaveBeenCalled();
    expect(host.onIdle).not.toHaveBeenCalled();
    act(() => fake.agentTasks.emit({ type: "ended", chatId: "chat-1", aborted: false, failed: true, idle: true }));
    expect(host.onFinished).toHaveBeenCalledWith("chat-1");
    expect(host.onIdle).toHaveBeenCalledTimes(1);
    expect(onEnded.mock.calls).toEqual([
      ["chat-1", { aborted: true, failed: false }],
      ["chat-1", { aborted: false, failed: true }],
    ]);
  });

  it("reads where commands run for the Rust turn, after a setup it waits on or starts, and passes the card's setup on", async () => {
    // The first read is the turn's own setup.
    const places: string[] = ["notSetUp", "notSetUp", "settingUp", "vm"];
    const done: string[] = [];
    const { manager } = await started({
      commandPlace: async () => places.shift() as never,
      sandboxSettled: async () => void done.push("settled"),
      setUpSandbox: async () => void done.push("setUp"),
    });
    act(() => fake.agentTasks.emit({ type: "setupRequest", requestId: "s1", chatId: "chat-1", model: "@cloud/a", isRetry: false, isContinuation: false, overBudget: false, hasContext: false, measuredKey: "" }));
    await vi.waitFor(() => expect(replies()).toHaveLength(1));
    const answered = () => fake.agentCalls.filter((call) => call.channel === "sandbox").map((call) => call.payload);
    const emit = (event: CoreEventBody) => act(() => fake.agentEvents.emit({ ...event, runId: "run-1", chatId: "chat-1" } as CoreAgentEvent));

    emit({ type: "sandbox", id: "x1", ask: "place" });
    await vi.waitFor(() => expect(answered()).toEqual([{ requestId: "x1", place: "notSetUp" }]));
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
  });

  it("answers a sandbox read that failed as no answer, so the Rust turn does not wait out its limit", async () => {
    await started({
      sandboxSettled: async () => {
        throw new Error("setup state unreadable");
      },
    });
    act(() => fake.agentEvents.emit({ runId: "run-1", chatId: "chat-1", type: "sandbox", id: "x1", ask: "settled" } as CoreAgentEvent));
    await vi.waitFor(() =>
      expect(fake.agentCalls.filter((call) => call.channel === "sandbox").map((call) => call.payload)).toEqual([{ requestId: "x1", place: null, failed: true }]),
    );
  });

  it("leaves a failed turn's quiet retry to Rust: the window sends nothing again and runs no turn of its own", async () => {
    const { manager } = await started();
    manager.send("chat-1", "hi");
    await vi.waitFor(() => expect(commands("send")).toHaveLength(1));
    const sent = tasks().length;
    const turns = web.turns;
    vi.useFakeTimers();
    try {
      // Rust retries an engine failure quietly itself; a retry here as well would send the turn again.
      act(() => fake.agentEvents.emit({ runId: "run-1", chatId: "chat-1", type: "failed", message: "fetch failed" } as CoreAgentEvent));
      act(() => fake.agentTasks.emit({ type: "ended", chatId: "chat-1", aborted: false, failed: true, idle: true }));
      await vi.advanceTimersByTimeAsync(10_000);
    } finally {
      vi.useRealTimers();
    }
    expect(tasks()).toHaveLength(sent);
    expect(web.turns).toBe(turns);
  });

  it("prices a finished turn with its children, records it, and has Rust show the price on the reply", async () => {
    const priced = { providerId: "p", kind: "billed" as const, costMicros: 10 };
    const recordMetrics = vi.fn();
    await started({ priceTurn: async () => priced as never, recordMetrics });
    const child = { model: "@cloud/b", promptTokens: 5, responseTokens: 1, responseMs: 1, loadMs: 0, totalMs: 1, promptMs: 0, tokensPerSecond: 1, timeToFirstTokenMs: null, contextWindow: 0, gpuPercent: null };
    act(() => fake.agentEvents.emit({ runId: "run-1", chatId: "chat-1", type: "childMetrics", metrics: child } as CoreAgentEvent));
    const row = { recordedAt: 1, workspaceId: "default", chatId: "chat-1", model: "@cloud/a", promptTokens: 100, responseTokens: 10, responseMs: 5, firstTokenMs: 1, loadMs: 0, taskMs: 9, loops: 1, tools: {}, aborted: false };
    act(() => fake.agentTasks.emit({ type: "metrics", chatId: "chat-1", runId: "run-1", messageId: "r1", aborted: false, row }));
    await vi.waitFor(() => expect(commands("replyCost")).toHaveLength(1));
    expect(commands("replyCost")[0]).toEqual({ type: "replyCost", chatId: "chat-1", messageId: "r1", cost: withChildCosts(priced, [priced]) });
    expect(recordMetrics).toHaveBeenCalledWith(expect.objectContaining({ model: "@cloud/a", chatId: "chat-1", costMicros: 10 }));
    expect(recordMetrics).toHaveBeenCalledWith(expect.objectContaining({ model: "@cloud/b", taskMs: 0 }));
  });

  it("puts a child's price on the reply of its own run only", async () => {
    const priced = { providerId: "p", kind: "billed" as const, costMicros: 10 };
    await started({ priceTurn: async () => priced as never });
    const child = { model: "@cloud/b", promptTokens: 5, responseTokens: 1, responseMs: 1, loadMs: 0, totalMs: 1, promptMs: 0, tokensPerSecond: 1, timeToFirstTokenMs: null, contextWindow: 0, gpuPercent: null };
    const row = { recordedAt: 1, workspaceId: "default", chatId: "chat-1", model: "@cloud/a", promptTokens: 100, responseTokens: 10, responseMs: 5, firstTokenMs: 1, loadMs: 0, taskMs: 9, loops: 1, tools: {}, aborted: false };
    // run-1 spawned a child and then failed, so it records no row; run-2 is the chat's next turn.
    act(() => fake.agentEvents.emit({ runId: "run-1", chatId: "chat-1", type: "childMetrics", metrics: child } as CoreAgentEvent));
    act(() => fake.agentEvents.emit({ runId: "run-1", chatId: "chat-1", type: "failed", message: "x" } as CoreAgentEvent));
    act(() => fake.agentTasks.emit({ type: "metrics", chatId: "chat-1", runId: "run-2", messageId: "r2", aborted: false, row }));
    await vi.waitFor(() => expect(commands("replyCost")).toHaveLength(1));
    expect(commands("replyCost")[0]).toMatchObject({ messageId: "r2", cost: withChildCosts(priced, []) });
  });

  it("says when Rust could not read a chat, so a send that did nothing is not silent", async () => {
    const { manager, store } = await started();
    (window.draggy!.agent as unknown as { task: unknown }).task = async () => ({ success: false, error: "database disk image is malformed", notRead: true });
    manager.send("chat-1", "Hello");
    await vi.waitFor(() => expect(store.onNotRead).toHaveBeenCalledWith("database disk image is malformed"));
  });

  it("folds without holding the chat's later commands, shows the marker, and lets Stop end it", async () => {
    const { manager } = await started();
    fake.taskValue = (command) => (command.type === "compact" ? "folding" : null);
    let outcome: string | undefined;
    void manager.compact("chat-1").then((done) => (outcome = done));
    await vi.waitFor(() => expect(commands("compact")).toHaveLength(1));
    manager.stop("chat-1");
    manager.send("chat-1", "Meanwhile");
    await vi.waitFor(() => expect(commands("send")).toHaveLength(1));
    expect(commands("stop")).toHaveLength(1);
    expect(outcome).toBeUndefined();
    act(() => fake.agentTasks.emit({ type: "folded", chatId: "chat-1", outcome: "failed" }));
    await vi.waitFor(() => expect(outcome).toBe("failed"));
    fake.taskValue = (command) => (command.type === "compact" ? "nothing" : null);
    expect(await manager.compact("chat-1")).toBe("nothing");
  });

  it("answers approvals, questions and research plans straight to the Rust turn", async () => {
    const { manager } = await started();
    const onApproval = vi.fn();
    manager.setChatContext("chat-1", { onApproval });
    act(() => fake.agentEvents.emit({ runId: "run-1", chatId: "chat-1", type: "approval", id: "a1", tool: "write_file", target: "/a", reason: "Edits" }));
    expect(onApproval).toHaveBeenCalledWith({ id: "a1", tool: "write_file", target: "/a", reason: "Edits" }, "chat-1");
    manager.answerApproval("a1", "sandbox");
    manager.answerQuestion("q1", { choices: ["A"], text: "" });
    const plan = { question: "Q", queries: ["q"], depth: "standard" };
    act(() => fake.agentEvents.emit({ runId: "run-1", chatId: "chat-1", type: "researchPlan", id: "p1", plan } as unknown as CoreAgentEvent));
    manager.answerQuestion("p1", null);
    await vi.waitFor(() => expect(fake.agentCalls.filter((call) => call.channel === "approve" || call.channel === "answer")).toHaveLength(3));
    expect(fake.agentCalls.filter((call) => call.channel !== "task").map((call) => [call.channel, call.payload])).toEqual([
      ["approve", { approvalId: "a1", kind: "tool", answer: "sandbox" }],
      ["answer", { questionId: "q1", reply: { choices: ["A"], text: "" } }],
      ["approve", { approvalId: "p1", kind: "research", plan: null }],
    ]);
  });

  it("shows a turn's writes through the store, never saving them", async () => {
    const { store } = await started();
    act(() => fake.agentEvents.emit({ runId: "run-1", chatId: "chat-1", type: "steps", steps: [], revision: 4, messageId: "r1" }));
    act(() => fake.agentEvents.emit({ runId: "run-1", chatId: "chat-1", type: "live", live: { model: "m" } } as unknown as CoreAgentEvent));
    expect(store.patches.map((event) => event.revision)).toEqual([4]);
  });

  it("imports the queues the web runtime kept, once, and leaves them in localStorage", async () => {
    localStorage.setItem("queue_chat-9", JSON.stringify([{ id: "q1", content: "Kept" }]));
    await started();
    expect(fake.chatCalls).toEqual([{ channel: "importQueues", args: [{ "chat-9": [{ id: "q1", content: "Kept" }] }] }]);
    expect(localStorage.getItem("queue_chat-9")).not.toBeNull();
    await started();
    expect(fake.chatCalls.filter((call) => call.channel === "importQueues")).toHaveLength(1);
  });
});

describe("useAgentRuns", () => {
  const input = (core?: CoreSessionWriter) => ({
    model: "qwen3:8b",
    settings: defaultSettings,
    environment: { webMode: "off" as const, codeExecution: false, libraryReady: false },
    workspaceId: "default",
    permission: { mode: "ask" as const, grants: [] },
    onGrant: vi.fn(),
    onFinished: vi.fn(),
    t: (key: string) => key,
    getSession: (chatId: string) => (chatId === "chat-1" ? session("chat-1") : undefined),
    addSession: vi.fn(),
    updateSession: vi.fn(),
    patchActiveMessage: vi.fn(),
    core,
  });

  it("keeps the web manager on web: no call reaches Rust's task manager", async () => {
    const { result } = renderHook(() => useAgentRuns(input()));
    act(() => result.current.send("chat-1", "hi"));
    await vi.waitFor(() => expect(web.turns).toBeGreaterThan(0));
    expect(tasks()).toEqual([]);
    expect(result.current.appendMessage).toBeUndefined();
  });

  it("listens with one manager under StrictMode, as one window has one", async () => {
    const store = writer();
    renderHook(() => useAgentRuns(input(store)), { wrapper: StrictMode });
    await vi.waitFor(() => expect(commands("attach")).toHaveLength(1));
    act(() => fake.chatState.emit({ chatId: "chat-1", revision: 1, queue: [] }));
    expect(store.stored).toHaveLength(1);
    act(() => fake.agentTasks.emit({ type: "ended", chatId: "chat-1", aborted: false, failed: false, idle: true }));
    expect(commands("attach")).toHaveLength(1);
  });

  it("runs the core manager when the window loaded on core", async () => {
    const turns = web.turns;
    const { result } = renderHook(() => useAgentRuns(input(writer())));
    act(() => result.current.send("chat-1", "hi"));
    await vi.waitFor(() => expect(commands("send")).toHaveLength(1));
    expect(web.turns).toBe(turns);
  });
});

describe("useSessions on core", () => {
  function storeWith(chats: ChatSession[]) {
    const saveChat = vi.fn(async () => ({ success: true }));
    Object.assign((window.draggy as unknown as { db: Record<string, unknown> }).db, {
      loadChats: async () => ({ success: true, chats }),
      saveChat,
      openNotice: async () => null,
    });
    const hook = renderHook(() => useSessions("core"));
    return { hook, saveChat };
  }

  it("shows a chat Rust sent without saving it, and drops an older write that arrives late", async () => {
    const { hook, saveChat } = storeWith([session("chat-1")]);
    await vi.waitFor(() => expect(hook.result.current.hydrated).toBe(true));
    const reply = { id: "r1", role: "assistant" as const, content: "" };
    act(() => hook.result.current.applyStored({ chatId: "chat-1", revision: 5, session: session("chat-1", { messages: [reply] }) }));
    act(() => hook.result.current.applyTurnPatch({ runId: "run-1", chatId: "chat-1", type: "patch", content: "Hi", textContent: "Hi", steps: [], revision: 6, messageId: "r1" }));
    act(() => hook.result.current.applyTurnPatch({ runId: "run-1", chatId: "chat-1", type: "patch", content: "Stale", textContent: "Stale", steps: [], revision: 4, messageId: "r1" }));
    expect(hook.result.current.getSession("chat-1")?.messages[0].content).toBe("Hi");
    // A write Rust sent before it heard of a delete does not bring the chat back.
    Object.assign((window.draggy as unknown as { db: Record<string, unknown> }).db, { deleteChat: async () => ({ success: true }) });
    act(() => hook.result.current.deleteSession("chat-1"));
    act(() => hook.result.current.applyStored({ chatId: "chat-1", revision: 7, session: session("chat-1") }));
    expect(hook.result.current.getSession("chat-1")).toBeUndefined();
    expect(saveChat).not.toHaveBeenCalled();
  });

  it("saves a rename and a pin field by field, and never saves a transcript write from the window", async () => {
    const { hook, saveChat } = storeWith([session("chat-1")]);
    await vi.waitFor(() => expect(hook.result.current.hydrated).toBe(true));
    act(() => hook.result.current.updateSession("chat-1", (chat) => ({ ...chat, title: "Renamed" })));
    act(() => hook.result.current.updateSession("chat-1", (chat) => ({ ...chat, pinned: true })));
    act(() => hook.result.current.updateSession("chat-1", (chat) => ({ ...chat, messages: [{ id: "m", role: "user", content: "x" }] })));
    await vi.waitFor(() => expect(fake.chatCalls).toHaveLength(2));
    expect(fake.chatCalls).toEqual([
      { channel: "patchMeta", args: ["chat-1", { title: "Renamed" }] },
      { channel: "patchMeta", args: ["chat-1", { pinned: true }] },
    ]);
    act(() => hook.result.current.addSession(session("chat-2")));
    await vi.waitFor(() => expect(commands("create")).toHaveLength(1));
    expect(saveChat).not.toHaveBeenCalled();
  });

  it("saves no chat when the window reloads or the app quits, so Rust's last save stands", async () => {
    let quit: (() => Promise<void>) | undefined;
    Object.assign(window.draggy as object, { onBeforeQuit: (flush: () => Promise<void>) => ((quit = flush), () => {}) });
    const { hook, saveChat } = storeWith([session("chat-1")]);
    await vi.waitFor(() => expect(hook.result.current.hydrated).toBe(true));
    act(() => hook.result.current.applyStored({ chatId: "chat-1", revision: 1, session: session("chat-1", { messages: [{ id: "m1", role: "user", content: "Hello" }] }) }));
    act(() => hook.result.current.updateSession("chat-1", (chat) => ({ ...chat, title: "Renamed" })));
    window.dispatchEvent(new Event("beforeunload"));
    await quit?.();
    expect(quit).toBeDefined();
    // The rename made just before the quit has been answered before main closes the database.
    expect(fake.chatCalls).toEqual([{ channel: "patchMeta", args: ["chat-1", { title: "Renamed" }] }]);
    expect(saveChat).not.toHaveBeenCalled();
  });

  it("deletes a chat only after the commands sent for it, so a create still on its way cannot bring it back", async () => {
    const order: string[] = [];
    const { hook } = storeWith([]);
    await vi.waitFor(() => expect(hook.result.current.hydrated).toBe(true));
    let created: () => void = () => {};
    const api = window.draggy as unknown as { agent: { task: unknown }; db: Record<string, unknown> };
    api.agent.task = (command: CoreTaskCommand) => {
      order.push(command.type);
      return command.type === "create" ? new Promise((resolve) => (created = () => resolve({ success: true }))) : Promise.resolve({ success: true });
    };
    api.db.deleteChat = async () => {
      order.push("delete");
      return { success: true };
    };
    act(() => hook.result.current.addSession(session("chat-2")));
    act(() => hook.result.current.deleteSession("chat-2"));
    await vi.waitFor(() => expect(order).toEqual(["create"]));
    created();
    await vi.waitFor(() => expect(order).toEqual(["create", "delete"]));
  });

  it("takes back a fork Rust could not read and says so, so no chat shows that would vanish at relaunch", async () => {
    const { hook } = storeWith([]);
    await vi.waitFor(() => expect(hook.result.current.hydrated).toBe(true));
    const api = window.draggy as unknown as { agent: { task: unknown } };
    api.agent.task = async () => ({ success: false, error: "Invalid request: unknown role", notRead: true });
    act(() => hook.result.current.addSession(session("fork-1")));
    expect(hook.result.current.getSession("fork-1")).toBeDefined();
    await vi.waitFor(() => expect(hook.result.current.getSession("fork-1")).toBeUndefined());
    expect(hook.result.current.sessions).toEqual([]);
    expect(hook.result.current.chatStorageProblem).toEqual({ key: "chatNotRead", values: { reason: "Invalid request: unknown role" } });
  });
});

describe("the queue card under core", () => {
  it("reaches Rust's task manager for steer, queue, edit, move, remove, clear and send now", async () => {
    const { manager } = await started();
    act(() => fake.chatState.emit({ chatId: "chat-1", revision: 1, queue: [{ id: "a", content: "first note" }, { id: "b", content: "second note" }] }));
    // Bound as AppShell binds it; the preview composer shows the queue of its own chat id.
    const queue = (tm: TaskManager): ComposerQueue => ({
      chatId: "preview",
      queue: tm.queues()["chat-1"] ?? [],
      pendingSteers: tm.pendingSteers()["chat-1"] ?? [],
      enqueue: (content, attachments) => tm.enqueue("chat-1", content, attachments),
      steer: (content) => tm.steer("chat-1", content),
      unsteer: (index) => tm.unsteer("chat-1", index),
      sendNow: (content, attachments) => tm.sendNow("chat-1", content, attachments),
      editQueued: (id, content) => tm.editQueued("chat-1", id, content),
      removeQueued: (id) => tm.removeQueued("chat-1", id),
      moveQueued: (id, offset) => tm.moveQueued("chat-1", id, offset),
      sendQueuedNow: (id) => tm.sendQueuedNow("chat-1", id),
    });
    render(
      <ComposerQueueContext.Provider value={queue(manager)}>
        <ComposerPreview generating attachedFiles={[]} />
      </ComposerQueueContext.Provider>,
    );
    const field = document.querySelector<HTMLTextAreaElement>("form textarea")!;
    fireEvent.change(field, { target: { value: "a note" } });
    fireEvent.keyDown(field, { key: "Enter" });
    fireEvent.change(field, { target: { value: "for later" } });
    fireEvent.keyDown(field, { key: "Enter", ctrlKey: true });
    fireEvent.click(screen.getAllByRole("button", { name: "Send now" })[1]);
    fireEvent.click(screen.getAllByRole("button", { name: "Remove from queue" })[0]);
    fireEvent.click(screen.getByRole("button", { name: "Clear" }));
    await vi.waitFor(() => expect(commands("removeQueued")).toHaveLength(3));
    expect(commands("steer")).toMatchObject([{ chatId: "chat-1", content: "a note" }]);
    expect(commands("enqueue")).toMatchObject([{ chatId: "chat-1", content: "for later" }]);
    expect(commands("sendQueuedNow")).toEqual([{ type: "sendQueuedNow", chatId: "chat-1", id: "b" }]);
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


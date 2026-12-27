// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentHost, AgentRequest, AgentResult } from "../agent/agentLoop";
import type { TaskHost } from "../agent/taskManager";
import type { AppSettings, ChatSession } from "../types";
import { fakeIndexedDb } from "./helpers/fakeIndexedDb";

/** What waits in a chat's queue is still there, whole, after the app starts again. */

const turns = vi.hoisted(() => [] as { request: AgentRequest; end: () => void }[]);

vi.mock("../agent/agentLoop", () => ({
  KEEP_ALIVE: "30m",
  runAgentTurn: (request: AgentRequest, _host: AgentHost) =>
    new Promise<AgentResult>((resolve) => {
      const result = { steps: [], textContent: "done", content: "done", exhausted: false, outOfContext: false };
      turns.push({ request, end: () => resolve(result as unknown as AgentResult) });
    }),
}));

const { createTaskManager } = await import("../agent/taskManager");

const PHOTO = { name: "photo.png", type: "image/png", content: "data:image/png;base64,AAAA" };
const AGENT = { id: "reviewer", permissions: "plan" as const, tools: ["read"], errors: [] };
const files = new Map<string, unknown>();

/** A fresh start of the app: a new manager, with only what storage holds. */
function started() {
  const sessions = new Map<string, ChatSession>([["chat-1", { id: "chat-1", title: "One", messages: [], updatedAt: 0, isGenerating: false }]]);
  const host: TaskHost = {
    getModel: () => "qwen3:8b",
    getSettings: () => ({ customInstructions: [] }) as unknown as AppSettings,
    getEnvironment: () => ({ webMode: "off", codeExecution: false, libraryReady: false }),
    getWorkspaceId: () => "default",
    getPermission: () => ({ mode: "auto", grants: [] }),
    onGrant: () => {},
    getSession: (chatId) => sessions.get(chatId),
    addSession: (session) => sessions.set(session.id, session),
    updateSession: (chatId, change) => void sessions.set(chatId, change(sessions.get(chatId)!)),
    patchActiveMessage: () => {},
    t: (key) => key,
  };
  const manager = createTaskManager(host);
  return { manager, queue: () => manager.queues()["chat-1"] ?? [], messages: () => sessions.get("chat-1")!.messages };
}

/** One run in which a message with everything it can have was queued behind a reply. */
function queuedBefore() {
  const { manager, queue } = started();
  manager.send("chat-1", "first");
  manager.enqueue("chat-1", "Review the page in this photo", [PHOTO], "/review", AGENT, "phone-1");
  expect(queue()).toHaveLength(1);
}

beforeEach(() => {
  turns.length = 0;
  files.clear();
  localStorage.clear();
  vi.stubGlobal("indexedDB", fakeIndexedDb(files));
});
afterEach(() => vi.unstubAllGlobals());

const written = () => vi.waitFor(() => expect(files.size).toBe(1));

describe("a queued message after a restart", () => {
  it("still has its files, its typed line, its agent and the device that sent it", async () => {
    queuedBefore();
    await written();
    const { queue } = started();
    await vi.waitFor(() => expect(queue()[0].attachments).toEqual([PHOTO]));
    expect(queue()).toEqual([
      { id: expect.any(String), content: "Review the page in this photo", attachments: [PHOTO], typedText: "/review", agent: AGENT, deviceId: "phone-1" },
    ]);
  });

  it("goes when its device is no longer paired", () => {
    queuedBefore();
    const { manager, queue } = started();
    manager.keepDevices!(["laptop-1"]);
    expect(queue()).toEqual([]);
  });

  it("is sent with its files, even when that is asked before they are read", async () => {
    queuedBefore();
    await written();
    const { manager, queue, messages } = started();
    manager.sendQueuedNow("chat-1", queue()[0].id);
    await vi.waitFor(() => expect(messages()[0]).toMatchObject({ content: "Review the page in this photo", typedText: "/review", attachments: [PHOTO] }));
    expect(queue()).toEqual([]);
  });

  it("waits for its files when the turn ahead of it ends first", async () => {
    queuedBefore();
    await written();
    const { manager, messages } = started();
    manager.regenerate("chat-1");
    manager.send("chat-1", "ahead");
    await vi.waitFor(() => expect(turns.length).toBeGreaterThan(1));
    turns.at(-1)!.end();
    await vi.waitFor(() => expect(messages().filter((one) => one.role === "user").map((one) => [one.content, one.attachments])).toEqual([
      ["ahead", undefined],
      ["Review the page in this photo", [PHOTO]],
    ]));
  });

  it("can be moved and reworded before its files are read, and keeps them through another restart", async () => {
    queuedBefore();
    await written();
    const { manager, queue } = started();
    manager.editQueued("chat-1", queue()[0].id, "Reworded");
    const again = started();
    await vi.waitFor(() => expect(again.queue()).toMatchObject([{ content: "Reworded", attachments: [PHOTO] }]));
  });

  it("loads from a queue saved before files and devices were kept", () => {
    localStorage.setItem("queue_chat-1", JSON.stringify([{ id: "q1", content: "Old" }, { id: "q2", content: "Older", agent: AGENT }]));
    expect(started().queue()).toEqual([{ id: "q1", content: "Old" }, { id: "q2", content: "Older", agent: AGENT }]);
  });

  it("is there without its files when they cannot be read", async () => {
    queuedBefore();
    vi.stubGlobal("indexedDB", undefined);
    const { manager, queue, messages } = started();
    manager.sendQueuedNow("chat-1", queue()[0].id);
    await vi.waitFor(() => expect(messages()[0]?.content).toBe("Review the page in this photo"));
  });
});

describe("a cleared message that is put back", () => {
  it("has its files again, now and after a restart, even when it was cleared before they were read", async () => {
    queuedBefore();
    await written();
    const { manager, queue } = started();
    const cleared = queue();
    manager.removeQueued("chat-1", cleared[0].id);
    await vi.waitFor(() => expect(files.size).toBe(0));
    manager.restoreQueued("chat-1", cleared);
    await vi.waitFor(() => expect(queue()).toMatchObject([{ content: "Review the page in this photo", attachments: [PHOTO], typedText: "/review", agent: AGENT, deviceId: "phone-1" }]));
    await written();
    const again = started();
    await vi.waitFor(() => expect(again.queue()[0].attachments).toEqual([PHOTO]));
  });

  it("stays away when its device was unpaired meanwhile", async () => {
    queuedBefore();
    const { manager, queue } = started();
    const cleared = [...queue(), { id: "own", content: "Mine" }];
    manager.removeQueued("chat-1", cleared[0].id);
    manager.keepDevices!([]);
    manager.restoreQueued("chat-1", cleared);
    await vi.waitFor(() => expect(queue().map((item) => item.id)).toEqual(["own"]));
  });
});

describe("the files of queued messages", () => {
  it("stay out of the storage that drafts need, and go with their message", async () => {
    const { manager, queue } = started();
    manager.send("chat-1", "first");
    manager.enqueue("chat-1", "with a photo", [PHOTO]);
    await written();
    expect(localStorage.getItem("queue_chat-1")).not.toContain("base64");
    manager.removeQueued("chat-1", queue()[0].id);
    await vi.waitFor(() => expect(files.size).toBe(0));
  });

  it("go at the next start when no queue has their message any more", async () => {
    queuedBefore();
    await written();
    files.set("left-behind", [PHOTO]);
    started();
    await vi.waitFor(() => expect([...files.keys()]).not.toContain("left-behind"));
    expect(files.size).toBe(1);
  });
});

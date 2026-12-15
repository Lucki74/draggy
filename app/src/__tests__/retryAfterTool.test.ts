// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createTaskManager, type TaskHost, type TaskManager } from "../agent/taskManager";
import { resetTailNotesForTests } from "../agent/agentLoop";
import { forgetContextSize, forgetModelInfo } from "../llama";
import { registerTool, resetRegistry } from "../tools/registry";
import type { AppSettings, ChatSession, MessageVersion } from "../types";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

/** Retry on a reply whose only trace is a tool that showed no row carries on from that tool's result. */

const MODEL = "retry-after-tool-model";
const SETTINGS = { customInstructions: [], hooks: [], hookTrust: {}, effort: "medium", webMode: "off", fitContext: 8192, compactLimit: null, fixedContextSize: null, agentRuntime: "web" } as unknown as AppSettings;
const STAGED = "TOOL RESULT (stage_file): Staged notes.md.";

let manager: TaskManager | null = null;
let runs = 0;

beforeEach(() => {
  installFakeDraggyApi();
  resetTailNotesForTests();
  resetRegistry();
  forgetModelInfo(MODEL);
  forgetContextSize(MODEL);
  runs = 0;
  registerTool({
    name: "stage_file",
    group: "git",
    description: "Stage a file.",
    parameters: { path: { type: "string", description: "The file." } },
    required: ["path"],
    usage: '{"path": "notes.md"} → stages it',
    annotations: {},
    run: async () => {
      runs++;
      return STAGED;
    },
  });
  const draggy = (window as unknown as { draggy: Record<string, unknown> }).draggy;
  draggy.gguf = {
    status: async () => ({ running: true, model: MODEL, contextSize: 32768 }),
    start: async () => ({ success: true }),
    listModels: async () => [{ filename: MODEL, contextLength: 32768, blockCount: 32, architecture: "gguf", fileType: 0, capabilities: ["tools"] }],
    onProgress: () => () => undefined,
  };
});

afterEach(async () => {
  manager?.stopAll();
  await vi.waitFor(() => expect(manager?.running() ?? []).toEqual([]));
  manager = null;
  clearFakeDraggyApi();
  vi.unstubAllGlobals();
});

const usage = { usage: { prompt_tokens: 10, completion_tokens: 5 }, timings: { predicted_ms: 100, predicted_n: 5, prompt_ms: 10, prompt_n: 10 } };
const stream = (events: unknown[]) => new Response([...events.map((event) => `data: ${JSON.stringify(event)}\n\n`), "data: [DONE]\n\n"].join(""), { status: 200 });

it("carries on from a tool that showed no row when its reply was cut on the next pass", async () => {
  const requests: { messages: { role: string; content: string }[] }[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      if (url !== "draggy-ai://chat") return new Response("", { status: 404 });
      requests.push(JSON.parse(String(init?.body)));
      if (requests.length === 1) {
        const call = { index: 0, id: "call_0", function: { name: "stage_file", arguments: JSON.stringify({ path: "notes.md" }) } };
        return stream([{ choices: [{ delta: { tool_calls: [call] }, finish_reason: "tool_calls" }], ...usage }]);
      }
      if (requests.length === 2) return stream([{ error: { kind: "provider-unreachable", message: "The stream closed before the reply finished." } }]);
      return stream([{ choices: [{ delta: { content: "Staged." }, finish_reason: "stop" }], ...usage }]);
    }),
  );

  const sessions = new Map<string, ChatSession>([["chat-1", { id: "chat-1", title: "chat-1", messages: [], updatedAt: 0, isGenerating: false }]]);
  const host: TaskHost = {
    getModel: () => MODEL,
    getSettings: () => SETTINGS,
    getEnvironment: () => ({ webMode: "off", codeExecution: false, libraryReady: false, hasFolder: true }),
    getWorkspaceId: () => "default",
    getPermission: () => ({ mode: "auto" as const, grants: [] }),
    onGrant: () => undefined,
    getSession: (chatId) => sessions.get(chatId),
    addSession: (session) => void sessions.set(session.id, session),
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
  manager = createTaskManager(host);
  const reply = () => sessions.get("chat-1")?.messages.at(-1);

  manager.send("chat-1", "Stage notes.md.");
  await vi.waitFor(() => expect(reply()?.failed).toBe(true));
  expect(requests).toHaveLength(2);
  expect(reply()?.toolResults).toEqual([STAGED]);

  manager.regenerate("chat-1");
  await vi.waitFor(() => expect(reply()?.textContent).toBe("Staged."));
  expect(runs).toBe(1);
  expect(requests).toHaveLength(3);
  expect(requests[2].messages.some((message) => message.role === "user" && message.content.includes(STAGED))).toBe(true);
  expect(reply()?.versions ?? []).toEqual([]);
});

// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { CoreTaskCommand } from "../agent/coreTasks";
import type { TaskHost } from "../agent/taskManager";
import { defaultSettings } from "../app/settings";
import { clearFakeDraggyApi, installFakeDraggyApi, type FakeApi } from "./helpers/draggyApi";

/** The setup the window sends a Rust turn carries what Rust words a failure with: the person's strings and the docs'
 * error page in their language, which Rust reads with a default and so never misses aloud. */

vi.mock("../llama", async (original) => ({
  ...(await original<typeof import("../llama")>()),
  getModelInfo: async () => ({ contextLength: 32768, capabilities: ["tools"], parameterCount: null, quantization: null }),
}));

const { createCoreTaskManager } = await import("../agent/coreTaskManager");

let fake: FakeApi;
beforeEach(() => {
  fake = installFakeDraggyApi();
});
afterEach(() => clearFakeDraggyApi());

it("sends a Rust turn the person's strings and the error page in their language", async () => {
  const host: TaskHost = {
    getModel: () => "qwen3:8b",
    getSettings: () => ({ ...defaultSettings, language: "fr" }),
    getEnvironment: () => ({ webMode: "off", codeExecution: false, libraryReady: false }),
    getWorkspaceId: () => "default",
    getPermission: () => ({ mode: "ask" as const, grants: [] }),
    onGrant: vi.fn(),
    getSession: () => undefined,
    addSession: vi.fn(),
    updateSession: vi.fn(),
    patchActiveMessage: vi.fn(),
    t: (key) => `fr:${key}`,
  };
  const manager = createCoreTaskManager(host, { applyStored: vi.fn(), applyTurnPatch: vi.fn(), onSaveFailed: vi.fn(), onNotRead: vi.fn() });
  const stop = manager.start?.();
  manager.configure(host);
  const tasks = () => fake.agentCalls.filter((call) => call.channel === "task").map((call) => call.payload as unknown as CoreTaskCommand);
  await vi.waitFor(() => expect(tasks().some((command) => command.type === "attach")).toBe(true));

  fake.agentTasks.emit({ type: "setupRequest", requestId: "s1", chatId: "chat-1", model: "qwen3:8b", isRetry: false, isContinuation: false, overBudget: false, hasContext: false, measuredKey: "" });
  const replies = () => fake.agentCalls.filter((call) => call.channel === "hostReply").map((call) => call.payload);
  await vi.waitFor(() => expect(replies()).toHaveLength(1));
  const setup = replies()[0].value as { strings: Record<string, string>; errorPage: string };
  expect(setup.strings.engineErrorLink).toBe("fr:engineErrorLink");
  expect(setup.errorPage).toBe("https://docs.draggy.org/fr/error");
  stop?.();
});

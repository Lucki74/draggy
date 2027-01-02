// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import type { CoreTaskCommand } from "../agent/coreTasks";
import type { TaskHost } from "../agent/taskManager";
import { defaultSettings } from "../app/settings";
import type { AppSettings, TurnSettings } from "../types";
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

/** The setup the window answers Rust's first setup request with, for a host with these settings. */
async function setupFor(
  settings: Partial<AppSettings>,
  workspaceId = "default",
  context?: { workspaceId: string; unattended: boolean },
  generation?: { personaId: string },
): Promise<Record<string, unknown>> {
  const host: TaskHost = {
    getModel: () => "qwen3:8b",
    getSettings: () => ({ ...defaultSettings, ...settings }),
    getEnvironment: () => ({ webMode: "off", codeExecution: false, libraryReady: false }),
    getWorkspaceId: () => workspaceId,
    getProjectInstructions: (id) => (id === "thesis" ? "Cite in APA style." : undefined),
    getPermission: () => ({ mode: "ask" as const, grants: [] }),
    onGrant: vi.fn(),
    getSession: () => (generation ? ({ id: "chat-1", messages: [], generation } as never) : undefined),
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

  const replies = () => fake.agentCalls.filter((call) => call.channel === "hostReply").map((call) => call.payload);
  const before = replies().length;
  if (context) manager.setChatContext("chat-1", context);
  fake.agentTasks.emit({ type: "setupRequest", requestId: "s1", chatId: "chat-1", model: "qwen3:8b", isRetry: false, isContinuation: false, hasContext: Boolean(context), measuredKey: "" });
  await vi.waitFor(() => expect(replies()).toHaveLength(before + 1));
  stop?.();
  return replies()[before].value as Record<string, unknown>;
}

it("sends a Rust turn the person's strings and the error page in their language", async () => {
  const setup = (await setupFor({ language: "fr" })) as { strings: Record<string, string>; errorPage: string };
  expect(setup.strings.engineErrorLink).toBe("fr:engineErrorLink");
  expect(setup.errorPage).toBe("https://docs.draggy.org/fr/error");
});

it("lays the chat's persona over a Rust turn's settings and tools", async () => {
  const persona = { id: "p1", name: "Tutor", instructions: "Teach.", model: "", voice: "", toolsOff: ["memory" as const] };
  const setup = await setupFor({ personas: [persona] }, "default", undefined, { personaId: "p1" });
  expect((setup.settings as AppSettings).customInstructions).toEqual(["Teach."]);
  expect(setup.autoMemory).toBeNull();
});

it("sends a Rust turn the user's hooks, and an untrusted project's as skipped", async () => {
  const user = { event: "PreToolUse", matcher: "write_file", command: "./check.sh", timeout: 30, enabled: true };
  const projectFile = { hooks: { Stop: [{ command: "./project.sh" }] } };
  (window.draggy!.files as unknown as Record<string, unknown>).read = async (workspaceId: string, path: string) =>
    workspaceId === "ws-1" && path === ".draggy/hooks.json" ? { success: true, text: JSON.stringify(projectFile) } : { success: false };
  const setup = await setupFor({ hooks: [user, { ...user, command: " " }] as never, hookTrust: {} }, "ws-1");
  expect(setup.hooks).toEqual({ user: [user], project: [], untrusted: true, unreadable: null, loadError: null });
});

it("sends a Rust turn both scopes' saved memories, or none with memory off", async () => {
  const user = [{ id: "m1", title: "Lives in Lyon", body: "Since 2020.", updated: 1 }];
  (window.draggy!.db as unknown as Record<string, unknown>).get = async (key: string) =>
    key === "memory.user" ? { success: true, value: JSON.stringify(user) } : { success: true, value: null };
  expect((await setupFor({ memoryEnabled: true, memoryProactive: false })).autoMemory).toEqual({ user, project: [], proactive: false });
  expect((await setupFor({ memoryEnabled: false })).autoMemory).toBeNull();
});

it("sends a Rust turn the instructions of the chat's own project", async () => {
  const told = async (...args: Parameters<typeof setupFor>) => ((await setupFor(...args)).settings as TurnSettings).projectInstructions;
  expect(await told({}, "thesis")).toBe("Cite in APA style.");
  expect(await told({}, "default")).toBeUndefined();
  expect(await told({}, "default", { workspaceId: "thesis", unattended: true })).toBe("Cite in APA style.");
});

it("sizes a project's files to the context the Rust turn runs with", async () => {
  const turn = vi.fn(async () => ({ success: true }));
  window.draggy!.projectFiles.turn = turn;
  await setupFor({}, "thesis");
  await setupFor({ fixedContextSize: 4096 }, "thesis");
  expect(turn.mock.calls).toEqual([["thesis", 32768], ["thesis", 4096]]);
});

it("gives a chat with its own context, such as a routine's, the hooks of its own project", async () => {
  const projectFile = { hooks: { Stop: [{ command: "./project.sh" }] } };
  (window.draggy!.files as unknown as Record<string, unknown>).read = async (workspaceId: string) =>
    workspaceId === "ws-routine" ? { success: true, text: JSON.stringify(projectFile) } : { success: false };
  const setup = await setupFor({ hooks: [], hookTrust: {} }, "ws-screen", { workspaceId: "ws-routine", unattended: true });
  expect(setup.hooks).toMatchObject({ project: [], untrusted: true });
  expect(setup.unattended).toBe(true);
});

/** The setup fields the Rust turn setup reads in `ipc/agent.rs`, which its test reads from the same file. */
const SETUP_CASES = JSON.parse(
  fs.readFileSync(path.resolve(import.meta.dirname, "../../../shared/fixtures/turnsetup/hooksAndMemory.json"), "utf8"),
) as { cases: { name: string; input: Record<string, unknown>; expected: unknown }[] };

describe("the hooks and memories a Rust turn is sent", () => {
  for (const testCase of SETUP_CASES.cases) {
    it(testCase.name, async () => {
      const input = testCase.input as {
        workspaceId: string;
        settings: Partial<AppSettings>;
        projectFile: string;
        userMemories: unknown[];
        /** Hashing the project file fails, the one way its read throws. */
        digestFails?: string;
      };
      if (input.digestFails) {
        vi.spyOn(crypto.subtle, "digest").mockRejectedValue(new Error(input.digestFails));
        onTestFinished(() => void vi.restoreAllMocks());
      }
      const draggy = window.draggy as unknown as { files: Record<string, unknown>; db: Record<string, unknown> };
      draggy.files.read = async (workspaceId: string, file: string) =>
        workspaceId === input.workspaceId && file === ".draggy/hooks.json" ? { success: true, text: input.projectFile } : { success: false };
      draggy.db.get = async (key: string) =>
        key === "memory.user" ? { success: true, value: JSON.stringify(input.userMemories) } : { success: true, value: null };
      const setup = await setupFor(input.settings, input.workspaceId);
      expect({ hooks: setup.hooks, autoMemory: setup.autoMemory }).toEqual(testCase.expected);
    });
  }
});

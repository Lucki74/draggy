// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import type { AppSettings, ChatSession, MessageVersion, PermissionMode } from "../types";
import { defaultSettings } from "../app/settings";
import { clearFakeDraggyApi, installFakeDraggyApi, type FakeApi } from "./helpers/draggyApi";

/** A Rust turn asks the window where commands run before each command. Whatever runs a chat under the "core" runtime
 * must answer, from that chat's own permission mode, or every command waits out the turn's limit. */

vi.mock("../llama", async (original) => ({
  ...(await original<typeof import("../llama")>()),
  getModelInfo: async () => ({ contextLength: 32768, capabilities: ["tools", "thinking"], parameterCount: null, quantization: null }),
}));

const { useAgentRuns } = await import("../app/useAgentRuns");
const { refreshSandbox } = await import("../app/sandbox");

let fake: FakeApi;

beforeEach(() => {
  fake = installFakeDraggyApi();
});

afterEach(() => {
  stopRuns?.();
  stopRuns = undefined;
  cleanup();
  clearFakeDraggyApi();
  localStorage.clear();
});

function renderRuns(mode: PermissionMode) {
  const sessions = new Map<string, ChatSession>([["chat-1", { id: "chat-1", title: "chat-1", messages: [], updatedAt: 0, isGenerating: false }]]);
  const { result, unmount } = renderHook(() =>
    useAgentRuns({
      model: "qwen3:8b",
      settings: { ...defaultSettings, agentRuntime: "core" } as AppSettings,
      environment: { webMode: "off", codeExecution: false, libraryReady: false, hasFolder: true, canRunCommands: true },
      workspaceId: "default",
      permission: { mode, grants: [] },
      onGrant: () => {},
      onFinished: () => {},
      t: (key) => key,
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
      // The window loaded on "core": Rust writes the chats.
      core: { applyStored: () => {}, applyTurnPatch: () => {}, onSaveFailed: () => {}, onNotRead: () => {} },
    }),
  );
  stopRuns = unmount;
  return result;
}

let stopRuns: (() => void) | undefined;

/** What Rust's task manager does for a turn: asks for its setup, then where commands run before a command. */
async function askPlace(chatId: string, hasContext = false): Promise<unknown> {
  const answered = () => fake.agentCalls.filter((call) => call.channel === "hostReply").length;
  const before = answered();
  act(() => fake.agentTasks.emit({ type: "setupRequest", requestId: `setup-${chatId}`, chatId, model: "qwen3:8b", isRetry: false, isContinuation: false, overBudget: false, hasContext, measuredKey: "" }));
  await vi.waitFor(() => expect(answered()).toBe(before + 1));
  const id = `run-${chatId}-sandbox-1`;
  act(() => fake.agentEvents.emit({ runId: `run-${chatId}`, chatId, type: "sandbox", id, ask: "place" }));
  await vi.waitFor(() => expect(fake.agentCalls.some((call) => call.channel === "sandbox" && call.payload.requestId === id)).toBe(true));
  return fake.agentCalls.find((call) => call.channel === "sandbox" && call.payload.requestId === id)!.payload;
}

describe("a Rust turn's question about where commands run", () => {
  for (const [mode, place] of [
    ["ask", "vm"],
    ["auto", "host"],
  ] as const) {
    it(`is answered for a chat in ${mode} mode`, async () => {
      // The fake app reports a ready sandbox.
      await refreshSandbox();
      const runs = renderRuns(mode);
      runs.current.send("chat-1", "Run the check.");
      expect(await askPlace("chat-1")).toEqual({ requestId: "run-chat-1-sandbox-1", place });
    });
  }

  it("is answered from the asking chat's own mode, not the one on screen", async () => {
    await refreshSandbox();
    const runs = renderRuns("ask");
    // A compare column or a routine keeps its own mode while another chat is on screen.
    act(() => runs.current.setChatContext("chat-2", { permission: { mode: "auto", grants: [] } }));
    expect(await askPlace("chat-2", true)).toEqual({ requestId: "run-chat-2-sandbox-1", place: "host" });
    expect(await askPlace("chat-1")).toEqual({ requestId: "run-chat-1-sandbox-1", place: "vm" });
  });
});

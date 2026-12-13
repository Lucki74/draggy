// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, renderHook } from "@testing-library/react";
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
  cleanup();
  clearFakeDraggyApi();
  localStorage.clear();
});

function renderRuns(mode: PermissionMode) {
  const sessions = new Map<string, ChatSession>([["chat-1", { id: "chat-1", title: "chat-1", messages: [], updatedAt: 0, isGenerating: false }]]);
  const { result } = renderHook(() =>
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
    }),
  );
  return result;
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
      await vi.waitFor(() => expect(fake.agentCalls.some((call) => call.channel === "run")).toBe(true));
      const runId = String(fake.agentCalls.find((call) => call.channel === "run")!.payload.runId);

      fake.agentEvents.emit({ runId, chatId: "chat-1", type: "sandbox", id: `${runId}-sandbox-1`, ask: "place" });
      await vi.waitFor(() =>
        expect(fake.agentCalls.filter((call) => call.channel === "sandbox").map((call) => call.payload)).toEqual([
          { requestId: `${runId}-sandbox-1`, place },
        ]),
      );
    });
  }
});

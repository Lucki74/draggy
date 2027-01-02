// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { prepareTurn } from "../agent/agentLoop";
import { defaultSettings } from "../app/settings";
import type { AppSettings } from "../types";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

/** What a turn in a Chat project asks of its files. */

const probe = vi.hoisted(() => ({ contextLength: 32768 as number | null }));
vi.mock("../llama", async (original) => ({
  ...(await original<typeof import("../llama")>()),
  getModelInfo: async () => ({ contextLength: probe.contextLength, capabilities: ["tools"], parameterCount: null, quantization: null }),
}));

const asked = vi.fn();

beforeEach(() => {
  probe.contextLength = 32768;
  installFakeDraggyApi();
  asked.mockReset().mockResolvedValue({ success: true, files: { whole: [{ name: "a.md", text: "x".repeat(900) }], searched: [], unread: [] } });
  window.draggy!.projectFiles.turn = asked;
});
afterEach(() => clearFakeDraggyApi());

const turnIn = (workspaceId: string, model = "qwen3:8b", settings: Partial<AppSettings> = {}) =>
  prepareTurn({
    model,
    settings: { ...defaultSettings, memoryEnabled: false, ...settings },
    environment: { webMode: "off", codeExecution: false, libraryReady: false },
    messages: [{ id: "u1", role: "user", content: "When is chapter two due?" }],
    workspaceId,
  });

it.each([
  ["the model's own", "qwen3:8b", 32768, {}, 32768],
  ["a fixed size", "qwen3:8b", 32768, { fixedContextSize: 4096 }, 4096],
  ["a server's model", "lmstudio/qwen3-8b", 4096, {}, 4096],
  ["a server that does not say", "lmstudio/qwen3-8b", null, {}, 8192],
])("sizes the files to the context: %s", async (_, model, contextLength, settings, expected) => {
  probe.contextLength = contextLength;
  await turnIn("thesis", model, settings);
  expect(asked).toHaveBeenCalledWith("thesis", expected);
});

it("counts the files as sent with every message, so a long chat is folded in time", async () => {
  const plain = await turnIn("default");
  const turn = await turnIn("thesis");
  expect(turn.wire[1].content).toContain("--- PROJECT FILE: a.md ---");
  expect(turn.promptParts.memoryChars).toBe(turn.wire[1].content.length);
  expect(turn.promptParts.systemChars).toBe(plain.promptParts.systemChars);
});

it("asks nothing in Chat itself", async () => {
  await turnIn("default");
  expect(asked).not.toHaveBeenCalled();
});

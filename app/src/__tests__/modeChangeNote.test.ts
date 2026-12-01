// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import { prepareTurn, recordSentMode, resetTailNotesForTests } from "../agent/agentLoop";
import type { TurnInput } from "../agent/agentLoop";
import { defaultSettings } from "../app/settings";
import type { PermissionMode } from "../types";

const turn = (mode: PermissionMode, id = "u1"): TurnInput => ({
  model: "provider/remote-model",
  settings: { ...defaultSettings, modelName: "provider/remote-model" },
  environment: { webMode: "off", codeExecution: false, libraryReady: false },
  messages: [{ id, role: "user", content: "Carry on" }],
  chatId: "chat-1",
  permission: { mode },
});

const lastUser = async (input: TurnInput) => {
  const { wire } = await prepareTurn(input);
  return String(wire.filter((entry) => entry.role === "user").at(-1)?.content);
};

beforeEach(resetTailNotesForTests);

describe("a permission mode switch", () => {
  it("says nothing on a chat's first turn", async () => {
    expect(await lastUser(turn("plan"))).not.toContain("permission mode changed");
  });

  it("tells the model once a sent turn ran in another mode", async () => {
    recordSentMode("chat-1", "plan");
    expect(await lastUser(turn("ask"))).toContain("[The permission mode changed from Plan to Ask.");
    recordSentMode("chat-1", "ask");
    expect(await lastUser(turn("ask", "u2"))).not.toContain("permission mode changed");
  });
});

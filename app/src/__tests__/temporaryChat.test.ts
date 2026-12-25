import { afterEach, describe, expect, it, vi } from "vitest";
import { newTemporaryChat, temporaryEnvironment, temporarySettings } from "../chat/temporaryChat";
import { draftKeyFor } from "../chat/useChatSession";
import { flushSessionSaves, queueSessionSave } from "../storage";
import { defaultSettings } from "../app/settings";
import type { ToolEnvironment } from "../tools/registry";

afterEach(() => {
  vi.useRealTimers();
  localStorage.clear();
});

describe("temporary chat", () => {
  const chat = () => ({
    ...newTemporaryChat("temp-1", "Temporary chat"),
    messages: [{ id: "m1", role: "user" as const, content: "a private question" }],
  });

  it("is never saved, by the queue or by the flush on quit", async () => {
    vi.useFakeTimers();
    queueSessionSave(chat());
    await vi.advanceTimersByTimeAsync(10_000);
    await flushSessionSaves([chat()]);
    expect(JSON.stringify({ ...localStorage })).not.toContain("a private question");
  });

  it("has no draft key", () => {
    expect(draftKeyFor(chat(), "chat")).toBe("");
    expect(draftKeyFor(newTemporaryChat("temp-2", "x"), "chat")).toBe("");
  });

  it("turns memory off and keeps only the web and question tools", () => {
    const environment = temporaryEnvironment({ memory: true, hasFolder: true, projectRoot: "/p" } as ToolEnvironment);
    expect(environment).toMatchObject({ memory: false, hasFolder: false, allowedGroups: ["web", "ask"] });
    expect(environment.projectRoot).toBeUndefined();

    const settings = temporarySettings({ ...defaultSettings, memoryEnabled: true });
    expect(settings.memoryEnabled).toBe(false);
    expect(settings.researchModelStart).toBe(false);
    expect(settings.hooks).toEqual([]);
  });
});

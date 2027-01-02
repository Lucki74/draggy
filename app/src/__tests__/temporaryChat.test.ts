import { afterEach, describe, expect, it, vi } from "vitest";
import { newTemporaryChat, temporaryEnvironment, temporarySettings } from "../chat/temporaryChat";
import { draftKeyFor, forgetDraft, readDraft, updateDraft } from "../chat/composerDrafts";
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

  it("keeps its draft in memory and never writes it, and drops it with the chat", async () => {
    vi.useFakeTimers();
    const key = draftKeyFor(newTemporaryChat("temp-2", "x"), "chat");
    const pasted = { type: "text/plain", name: "pasted-1.txt", content: "a private paste" };
    updateDraft(key, () => ({ text: "a private draft", files: [pasted] }));
    await vi.advanceTimersByTimeAsync(10_000);
    expect(JSON.stringify({ ...localStorage })).not.toContain("private");
    expect(readDraft(key).text).toBe("a private draft");

    forgetDraft("temp-2");
    expect(readDraft(key)).toMatchObject({ text: "", files: [], reading: [] });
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

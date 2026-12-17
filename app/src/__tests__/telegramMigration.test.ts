// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { loadSettings } from "../app/settings";
import { SETTINGS_KEY } from "../storage";

afterEach(() => localStorage.clear());

describe("settings saved with the Telegram gateway", () => {
  it("drops its settings and its map of chats", () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ telegramWorkspaceId: "p1", telegramMode: "code", language: "fr" }));
    localStorage.setItem("draggy_telegram_chats", JSON.stringify({ "42": "chat-1" }));
    const loaded = loadSettings();
    expect(loaded).not.toHaveProperty("telegramWorkspaceId");
    expect(loaded).not.toHaveProperty("telegramMode");
    expect(loaded.language).toBe("fr");
    expect(localStorage.getItem("draggy_telegram_chats")).toBeNull();
    expect(localStorage.getItem(SETTINGS_KEY)).not.toContain("telegram");
  });
});

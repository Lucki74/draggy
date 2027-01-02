// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { loadSettings } from "../app/settings";
import { findMemory } from "../project/memory";
import { SETTINGS_KEY } from "../storage";

afterEach(() => {
  localStorage.clear();
});

describe("auto memory with 1.x data", () => {
  it("drops a stored off value from an earlier build instead of failing", () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ autoMemory: false, language: "fr" }));
    const loaded = loadSettings();
    expect(loaded).not.toHaveProperty("autoMemory");
    expect(loaded.language).toBe("fr");
  });

  it("still reads a 1.x AGENTS.md as the project instructions", async () => {
    const files: Record<string, string> = { "AGENTS.md": "Use pnpm", ".draggy/memory.md": "- [m1] Likes tabs" };
    const found = await findMemory(async (path) => files[path] ?? null, "/repo");
    expect(found).toEqual({ path: "AGENTS.md", text: "Use pnpm" });
  });
});

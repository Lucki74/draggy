// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { loadSettings } from "../app/settings";
import { findMemory } from "../project/memory";
import MemoryEditor, { type MemoryTab } from "../project/MemoryEditor";
import { SETTINGS_KEY } from "../storage";
import { translations } from "../translations";

const en = (key: string) => translations.en[key];

afterEach(() => {
  cleanup();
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

describe("memory editor states", () => {
  const tabs = (overrides: Partial<MemoryTab> = {}): MemoryTab[] => [
    {
      id: "instructions",
      label: "Project memory",
      path: "AGENTS.md",
      initial: "Use pnpm",
      onSave: async () => null,
      ...overrides,
    },
  ];

  it("shows the error and stays open when a save fails", async () => {
    let closed = false;
    render(
      <MemoryEditor
        tabs={tabs({ onSave: async () => "Disk full" })}
        t={en}
        onClose={() => {
          closed = true;
        }}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: en("save") }));
    expect((await screen.findByRole("alert")).textContent).toContain("Disk full");
    expect(closed).toBe(false);
  });
});

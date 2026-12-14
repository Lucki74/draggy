// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import MemoryPage from "../settings/MemoryPage";
import { USER_MEMORY_DB_KEY, projectMemoryDbKey, type Memory } from "../project/autoMemory";
import { translations } from "../translations";
import type { AppSettings, Workspace } from "../types";
import { memoryChannel } from "./helpers/memoryChannel";

const en = (key: string) => translations.en[key] ?? key;
const rows = new Map<string, string>();
const SETTINGS = { memoryEnabled: true, memoryProactive: true } as AppSettings;
const PROJECT = { id: "ws1", name: "Site", rootPath: "/site" } as Workspace;

const stored = (key: string): Memory[] => JSON.parse(rows.get(key) ?? "[]");

beforeEach(() => {
  rows.clear();
  window.draggy = {
    db: {
      get: async (key: string) => ({ success: true, value: rows.get(key) ?? null }),
    },
    memory: memoryChannel(rows),
  } as never;
});

afterEach(() => {
  cleanup();
  delete (window as { draggy?: unknown }).draggy;
});

function show(onUpdate = vi.fn()) {
  render(<MemoryPage settings={SETTINGS} onUpdate={onUpdate} projects={[PROJECT]} t={en} />);
  return onUpdate;
}

describe("the Memory settings page", () => {
  it("lists memories about the user, by topic, and per project", async () => {
    rows.set(USER_MEMORY_DB_KEY, JSON.stringify([
      { id: "m1", title: "Lives in Lyon", body: "Since 2020.", updated: 1 },
      { id: "m2", title: "Plays jazz guitar", body: "Bebop.", topic: "music", updated: 2 },
    ]));
    rows.set(projectMemoryDbKey("ws1"), JSON.stringify([{ id: "m1", title: "Uses pnpm", body: "Not npm.", updated: 3 }]));
    show();
    expect(await screen.findByText("Lives in Lyon")).toBeTruthy();
    expect(screen.getByText("Topic: music")).toBeTruthy();
    expect(screen.getByText("Plays jazz guitar")).toBeTruthy();
    expect(screen.getByText("Site")).toBeTruthy();
    expect(screen.getByText("Uses pnpm")).toBeTruthy();
  });

  it("shows the empty state and turns saving on its own off", async () => {
    const onUpdate = show();
    expect(await screen.findByText(en("autoMemoryEmpty"))).toBeTruthy();
    fireEvent.click(screen.getByRole("switch", { name: en("memoryProactive") }));
    expect(onUpdate).toHaveBeenCalledWith({ memoryProactive: false });
  });

  it("adds a memory and shows a refusal in the dialog", async () => {
    show();
    fireEvent.click(await screen.findByRole("button", { name: en("memoryAdd") }));
    fireEvent.click(screen.getByRole("button", { name: en("save") }));
    expect((await screen.findByRole("alert")).textContent).toBe(en("memoryEmpty"));

    fireEvent.change(screen.getByLabelText(en("memoryTitle")), { target: { value: "Has a cat" } });
    fireEvent.change(screen.getByLabelText(en("memoryBody")), { target: { value: "Named Miso." } });
    fireEvent.change(screen.getByLabelText(en("memoryTopicField")), { target: { value: "Pets" } });
    fireEvent.click(screen.getByRole("button", { name: en("save") }));
    expect(await screen.findByText("Has a cat")).toBeTruthy();
    expect(stored(USER_MEMORY_DB_KEY)[0]).toMatchObject({ title: "Has a cat", topic: "pets" });
  });

  it("says a save failed and keeps the stored list when it cannot be read", async () => {
    const kept = JSON.stringify([{ id: "m1", title: "Lives in Lyon", body: "Since 2020.", updated: 1 }]);
    rows.set(USER_MEMORY_DB_KEY, kept);
    const unreadable = new Set([USER_MEMORY_DB_KEY]);
    window.draggy = {
      // The old direct write is still there, so a build that took the unread list as empty would overwrite it.
      db: { get: async () => ({ success: false }), set: async (key: string, value: string) => (rows.set(key, value), { success: true }) },
      memory: memoryChannel(rows, unreadable),
    } as never;
    show();
    fireEvent.click(await screen.findByRole("button", { name: en("memoryAdd") }));
    fireEvent.change(screen.getByLabelText(en("memoryTitle")), { target: { value: "Has a cat" } });
    fireEvent.change(screen.getByLabelText(en("memoryBody")), { target: { value: "Named Miso." } });
    fireEvent.click(screen.getByRole("button", { name: en("save") }));
    expect((await screen.findByRole("alert")).textContent).toBe(en("memorySaveFailed"));
    expect(rows.get(USER_MEMORY_DB_KEY)).toBe(kept);
  });

  it("deletes a memory after asking", async () => {
    rows.set(USER_MEMORY_DB_KEY, JSON.stringify([{ id: "m1", title: "Lives in Lyon", body: "Since 2020.", updated: 1 }]));
    show();
    fireEvent.click(await screen.findByText("Lives in Lyon"));
    fireEvent.click(screen.getByRole("button", { name: en("memoryDelete") }));
    expect(screen.getByText(en("memoryDeleteConfirm").replace("{title}", "Lives in Lyon"))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: en("memoryDelete") }));
    await waitFor(() => expect(stored(USER_MEMORY_DB_KEY)).toEqual([]));
    await waitFor(() => expect(screen.queryByText("Lives in Lyon")).toBeNull());
  });
});

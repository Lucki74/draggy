// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "../App";
import { SearchDialog } from "../app/SearchDialog";
import { SETTINGS_KEY, flushSessionSaves } from "../storage";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import type { ChatSession } from "../types";

const chat = (id: string, title: string, minutesAgo: number): ChatSession => ({
  id,
  title,
  updatedAt: Date.now() - minutesAgo * 60_000,
  isGenerating: false,
  messages: [{ id: `${id}-1`, role: "user", content: `asked in ${title}` }],
});

const dialog = (sessions: ChatSession[]) => ({
  open: true,
  commands: false,
  sessions,
  chatOnScreen: null,
  chatEntry: (session: ChatSession, category: string) => ({ id: `session-${session.id}`, label: session.title, category, onSelect: () => {} }),
  language: "en",
  items: [],
  onClose: () => {},
  t: (key: string) => key,
});

describe("Ctrl+K in the app", () => {
  beforeEach(() => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    installFakeDraggyApi();
    const db = (window as unknown as { draggy: { db: Record<string, unknown> } }).draggy.db;
    Object.assign(db, {
      loadChats: async () => ({ success: true, chats: [chat("now", "On screen", 1), chat("old", "Oldest", 30), chat("last", "The one before", 5)] }),
      saveChat: async () => ({ success: true }),
    });
  });

  afterEach(async () => {
    cleanup();
    await flushSessionSaves();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  const press = (key: string, more: KeyboardEventInit = {}) => act(async () => void fireEvent.keyDown(document.activeElement ?? document.body, { key, ctrlKey: true, ...more }));
  const opened = async (id: string) => {
    await waitFor(() => expect(document.querySelector("[data-session-row][aria-current=page]")?.getAttribute("data-session-row")).toBe(id));
    // The row is there a moment before the keys know of it.
    await act(() => new Promise<void>((go) => setTimeout(go)));
  };
  const rows = () => within(screen.getByRole("dialog")).getAllByRole("option").map((row) => row.textContent);

  it("offers the other chats, newest first, and Enter goes back and forth between two", async () => {
    render(<App />);
    await opened("now");
    await press("k");
    // Each with what was last said in it.
    expect(rows()).toEqual(["The one beforeasked in The one before", "Oldestasked in Oldest"]);
    await press("Enter", { ctrlKey: false });
    await opened("last");
    expect(screen.queryByRole("dialog")).toBeNull();

    await press("k");
    expect(rows()).toEqual(["On screenasked in On screen", "Oldestasked in Oldest"]);
  });

  it("goes to the chat before with Ctrl+Tab and back with Ctrl+Shift+Tab, as each web view names the key", async () => {
    render(<App />);
    await opened("now");
    await press("Tab");
    await opened("last");
    await press("Unidentified", { code: "Tab", keyCode: 9, shiftKey: true });
    await opened("now");
    await press("Tab", { shiftKey: true });
    await opened("old");
  });

  it("lists every command with Ctrl+Shift+P, and names each settings page once", async () => {
    render(<App />);
    await opened("now");
    await press("P", { shiftKey: true });
    const listed = rows();
    expect(listed.some((row) => row?.startsWith("New chat"))).toBe(true);
    expect(listed).toContain("Chat");
    expect(listed).toContain("Code");
    expect(new Set(listed).size).toBe(listed.length);
  });

  it("keeps the order while it is open, whichever chat gets an answer meanwhile", async () => {
    const { rerender } = render(<SearchDialog {...dialog([chat("a", "First", 1), chat("b", "Second", 2)])} />);
    rerender(<SearchDialog {...dialog([chat("a", "First", 1), chat("b", "Second", 0)])} />);
    expect(rows()).toEqual(["Firstasked in First", "Secondasked in Second"]);
    rerender(<SearchDialog {...dialog([chat("a", "First", 1), chat("b", "Second", 0)])} open={false} />);
    rerender(<SearchDialog {...dialog([chat("a", "First", 1), chat("b", "Second", 0)])} />);
    expect(rows()).toEqual(["Secondasked in Second", "Firstasked in First"]);
  });

  it("reads the chats that are only on disk one at a time, and each once", async () => {
    const db = (window as unknown as { draggy: { db: Record<string, unknown> } }).draggy.db;
    const all = [chat("now", "On screen", 1), chat("a", "First", 2), chat("b", "Second", 3), chat("c", "Third", 4)];
    const asked: string[] = [];
    const waiting: (() => void)[] = [];
    const readAtStart: string[] = [];
    let palette = false;
    Object.assign(db, {
      loadChats: async () => ({ success: true, chats: all.map((one) => ({ ...one, messages: null, messageCount: 1 })) }),
      loadChat: async (id: string) => {
        if (palette) {
          asked.push(id);
          await new Promise<void>((go) => waiting.push(go));
          if (id === "b") return { success: false, error: "damaged" };
        } else {
          readAtStart.push(id);
        }
        return { success: true, chat: all.find((one) => one.id === id) };
      },
    });
    render(<App />);
    await opened("now");
    // On a slow computer the open chat is read after its row is there.
    await waitFor(() => expect(readAtStart).toEqual(["now"]));
    palette = true;
    await press("k");
    // The list is there before any of them is read.
    expect(rows().map((row) => row?.trim())).toEqual(["First", "Second", "Third"]);
    expect(asked).toEqual(["a"]);
    for (const done of [["a", "b"], ["a", "b", "c"], ["a", "b", "c"]]) {
      await act(async () => waiting.shift()!());
      await waitFor(() => expect(asked).toEqual(done));
    }
    // One that cannot be read does not hold up the next.
    await waitFor(() => expect(rows().map((row) => row?.trim())).toEqual(["Firstasked in First", "Second", "Thirdasked in Third"]));
  });
});

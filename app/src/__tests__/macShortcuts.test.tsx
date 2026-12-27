// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import App from "../App";
import { ComposerQueueContext, type ComposerQueue } from "../chat/composerQueue";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";
import { ShortcutsSheet } from "../ui/ShortcutsSheet";
import { SETTINGS_KEY } from "../storage";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

/** The same app on each system: macOS takes Command for the app's keys and leaves Ctrl to the system. */

const MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";
const WINDOWS = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko)";
const LINUX = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko)";
const t = (key: string) => translations.en[key] || key;

function runOn(userAgent: string) {
  Object.defineProperty(window.navigator, "userAgent", { value: userAgent, configurable: true });
}

afterEach(() => {
  cleanup();
  delete (window.navigator as { userAgent?: string }).userAgent;
});

const MAC_KEYS: Record<string, KeyboardEventInit> = {
  "⌃": { ctrlKey: true },
  "⌥": { altKey: true },
  "⇧": { shiftKey: true },
  "⌘": { metaKey: true },
};

/** The key presses a shown label asks for, read back from the label alone. */
function pressesFor(label: string): KeyboardEventInit {
  const named: Record<string, string> = { "↩": "Enter", "⇥": "Tab", Space: " " };
  if (/^[⌃⌥⇧⌘]*[↩⇥]$|^[⌃⌥⇧⌘]+/.test(label)) {
    const modifiers = [...label].filter((char) => MAC_KEYS[char]);
    const rest = label.slice(modifiers.length);
    return Object.assign({ key: named[rest] ?? rest }, ...modifiers.map((char) => MAC_KEYS[char]));
  }
  const parts = label.split("+");
  const rest = parts.pop()!;
  return {
    key: named[rest] ?? rest,
    ctrlKey: parts.includes("Ctrl"),
    shiftKey: parts.includes("Shift"),
    altKey: parts.includes("Alt"),
  };
}

function queueFixture(): ComposerQueue {
  return {
    chatId: "preview",
    running: true,
    queue: [],
    enqueue: vi.fn(),
    steer: vi.fn(),
    sendNow: vi.fn(),
    editQueued: vi.fn(),
    removeQueued: vi.fn(),
    moveQueued: vi.fn(),
    sendQueuedNow: vi.fn(),
  };
}

function renderGenerating(queue: ComposerQueue) {
  render(
    <ComposerQueueContext.Provider value={queue}>
      <ComposerPreview generating attachedFiles={[]} />
    </ComposerQueueContext.Provider>,
  );
  const field = document.querySelector<HTMLTextAreaElement>("form textarea")!;
  fireEvent.change(field, { target: { value: "a note" } });
  return field;
}

describe("the composer's keys while a reply generates", () => {
  it.each([
    ["macOS", MAC, ["↩", "⌘↩", "⇧⌘↩"]],
    ["Windows", WINDOWS, ["Enter", "Ctrl+Enter", "Ctrl+Shift+Enter"]],
    ["Linux", LINUX, ["Enter", "Ctrl+Enter", "Ctrl+Shift+Enter"]],
  ])("on %s each hint shows the keys that do what it says", (_system, userAgent, labels) => {
    runOn(userAgent);
    const actions = ["steer", "enqueue", "sendNow"] as const;
    actions.forEach((action, index) => {
      const queue = queueFixture();
      const field = renderGenerating(queue);
      const hints = [...document.querySelectorAll("form button kbd")].map((kbd) => kbd.textContent);
      expect(hints).toEqual(labels);

      fireEvent.keyDown(field, pressesFor(hints[index]!));

      for (const other of actions) expect(queue[other]).toHaveBeenCalledTimes(other === action ? 1 : 0);
      cleanup();
    });
  });

  it.each([
    ["Ctrl+Enter", { ctrlKey: true }],
    ["Ctrl+Shift+Enter", { ctrlKey: true, shiftKey: true }],
  ])("on macOS %s sends nothing, since Ctrl stays with the system", (_name, modifiers) => {
    runOn(MAC);
    const queue = queueFixture();
    const field = renderGenerating(queue);

    fireEvent.keyDown(field, { key: "Enter", ...modifiers });

    expect(queue.enqueue).not.toHaveBeenCalled();
    expect(queue.steer).not.toHaveBeenCalled();
    expect(queue.sendNow).not.toHaveBeenCalled();
  });
});

describe("the shortcuts sheet on macOS", () => {
  it("names Command for the app's keys and Ctrl only where macOS uses it too", () => {
    runOn(MAC);
    render(<ShortcutsSheet open onClose={() => {}} t={t} />);
    const keys = [...screen.getByRole("dialog").querySelectorAll("kbd")].map((kbd) => kbd.textContent ?? "");

    expect(keys).toContain("⌘K");
    expect(keys).toContain("⇧⌘P");
    expect(keys).toContain("⌥⌘B");
    expect(keys.filter((key) => key.includes("⌃"))).toEqual(["⌃⇥", "⌃⇧⇥"]);
    expect(keys.filter((key) => /Ctrl|Cmd/.test(key))).toEqual([]);
  });
});

describe("the app's own keys", () => {
  beforeEach(() => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    installFakeDraggyApi();
  });

  afterEach(() => {
    clearFakeDraggyApi();
    localStorage.clear();
  });

  const shortcuts: [string, string, () => boolean][] = [
    ["Mod+K", "k", () => Boolean(screen.queryByRole("combobox", { name: t("commandPalettePlaceholder") }))],
    ["Mod+Shift+P", "P", () => Boolean(screen.queryByRole("combobox", { name: t("commandPalettePlaceholder") }))],
    ["Mod+/", "/", () => Boolean(screen.queryByRole("dialog", { name: t("keyboardShortcuts") }))],
    ["Mod+,", ",", () => document.querySelector("[aria-hidden='false'].z-20") !== null],
    ["Mod+Shift+X", "X", () => screen.getByRole("radio", { name: t("codeMode") }).getAttribute("aria-checked") === "true"],
    ["Mod+B", "b", () => document.querySelector("[data-region='sidebar']")?.hasAttribute("inert") === true],
  ];

  async function press(userAgent: string, combo: string, key: string, modifiers: KeyboardEventInit) {
    runOn(userAgent);
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" });
    const composer = await vi.waitFor(() => document.querySelector("form textarea") ?? Promise.reject(new Error("no composer")));
    await act(async () => {
      fireEvent.keyDown(composer, { key, shiftKey: combo.includes("Shift"), ...modifiers });
    });
  }

  it.each(shortcuts)("%s takes Command on macOS", async (combo, key, opened) => {
    await press(MAC, combo, key, { metaKey: true });
    expect(opened()).toBe(true);
  });

  it.each(shortcuts)("%s leaves Ctrl to the system on macOS", async (combo, key, opened) => {
    await press(MAC, combo, key, { ctrlKey: true });
    expect(opened()).toBe(false);
  });

  it.each(shortcuts)("%s still takes Ctrl on Windows", async (combo, key, opened) => {
    await press(WINDOWS, combo, key, { ctrlKey: true });
    expect(opened()).toBe(true);
  });
});

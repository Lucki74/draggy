// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import App from "../App";
import ApprovalCard from "../chat/ApprovalCard";
import { updateDraft } from "../chat/composerDrafts";
import { Dialog } from "../ui/Dialog";
import { Menu } from "../ui/Menu";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";
import { SETTINGS_KEY } from "../storage";
import { translations } from "../translations";
import { runAgentTurn } from "../agent/agentLoop";
import type { SearchStep } from "../types";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";

vi.mock("../agent/agentLoop", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../agent/agentLoop")>();
  return { ...actual, runAgentTurn: vi.fn(actual.runAgentTurn) };
});

/** The user can always just type: the words land in the chat box, whatever was clicked before. */

const t = (key: string) => translations.en[key] || key;
const box = () => document.querySelector<HTMLTextAreaElement>("form textarea")!;

/** A key press as a browser handles it: what the page leaves alone is written where the focus is by then. */
function press(key: string, init: KeyboardEventInit = {}) {
  const goesOn = fireEvent.keyDown(document.activeElement ?? document.body, { key, ...init });
  const field = document.activeElement;
  if (!goesOn || key.length !== 1 || init.ctrlKey || init.metaKey) return;
  if (!(field instanceof HTMLTextAreaElement || field instanceof HTMLInputElement)) return;
  const at = field.selectionStart ?? field.value.length;
  fireEvent.change(field, { target: { value: field.value.slice(0, at) + key + field.value.slice(at) } });
}

const type = (text: string) => [...text].forEach((key) => press(key));

/** jsdom does not know how the focus got somewhere, so the test says it. As in Chromium, the first key
 * press shows the ring on a clicked button as well. */
function focusOn(element: HTMLElement, how: "mouse" | "keyboard") {
  let ring = how === "keyboard";
  const matches = element.matches.bind(element);
  element.matches = ((selector: string) => (selector === ":focus-visible" ? ring : matches(selector))) as typeof element.matches;
  window.addEventListener("keydown", () => (ring = true), { capture: true, once: true });
  if (how === "keyboard") fireEvent.keyDown(document.body, { key: "Tab" });
  else fireEvent.pointerDown(element);
  act(() => element.focus());
}

const asMac = () => vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)");

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("typing with nothing focused", () => {
  it("starts in the chat box, with each character once", () => {
    render(<ComposerPreview />);
    type("hi there");
    expect(box().value).toBe("hi there");
    expect(document.activeElement).toBe(box());
  });

  it("goes on at the end of a draft, wherever the caret was", () => {
    render(<ComposerPreview />);
    fireEvent.change(box(), { target: { value: "Fix the" } });
    box().setSelectionRange(0, 0);
    act(() => box().blur());
    type("m");
    expect(box().value).toBe("Fix them");
  });

  it.each(["mouse", "keyboard"] as const)("works in the transcript, which takes the focus itself, reached with the %s", (how) => {
    render(
      <>
        <div data-region="transcript" tabIndex={-1} />
        <ComposerPreview />
      </>,
    );
    focusOn(document.querySelector<HTMLElement>("[data-region='transcript']")!, how);
    type("a");
    expect(box().value).toBe("a");
  });

  it("works after a click on a button such as Copy", () => {
    render(
      <>
        <button>Copy</button>
        <ComposerPreview />
      </>,
    );
    focusOn(screen.getByText("Copy"), "mouse");
    type("a");
    expect(box().value).toBe("a");
  });

  it.each(["Chromium", "WebKit, which does not focus a clicked button"])("works after Escape closed a menu opened with the mouse in %s", (engine) => {
    render(
      <>
        <ComposerPreview />
        <Menu label="More" items={[{ id: "a", label: "Archive", onSelect: () => {} }]} trigger={(props) => <button {...props}>open</button>} />
      </>,
    );
    const button = screen.getByText("open");
    if (engine === "Chromium") focusOn(button, "mouse");
    else fireEvent.pointerDown(button);
    fireEvent.click(button);
    press("Escape");
    expect(document.activeElement).toBe(button);
    type("a");
    expect(box().value).toBe("a");
  });

  it.each([
    ["a dead key", { key: "Dead" }],
    ["AltGr on Windows", { key: "@", ctrlKey: true, altKey: true, modifierAltGraph: true }],
    ["AltGr on Linux", { key: "@", modifierAltGraph: true }],
    ["a capital", { key: "A", shiftKey: true }],
    ["a letter outside Latin", { key: "ж" }],
    ["pasting", { key: "v", keyCode: 86, ctrlKey: true }],
    ["pasting on a Russian layout", { key: "м", keyCode: 86, ctrlKey: true }],
  ])("takes %s", (_what, { key, ...init }) => {
    render(<ComposerPreview />);
    press(key, init);
    expect(document.activeElement).toBe(box());
  });

  it.each([
    ["Option and a letter", { key: "å", altKey: true }],
    ["Command+V", { key: "v", keyCode: 86, metaKey: true }],
  ])("takes %s on macOS", (_what, { key, ...init }) => {
    asMac();
    render(<ComposerPreview />);
    press(key, init);
    expect(document.activeElement).toBe(box());
  });
});

describe("typing leaves the focus alone", () => {
  it.each([
    ["Space", { key: " " }],
    ["Enter", { key: "Enter" }],
    ["Tab", { key: "Tab" }],
    ["Escape", { key: "Escape" }],
    ["ArrowDown", { key: "ArrowDown" }],
    ["PageUp", { key: "PageUp" }],
    ["Home", { key: "Home" }],
    ["End", { key: "End" }],
    ["a function key", { key: "F5" }],
    ["Shift alone", { key: "Shift", shiftKey: true }],
    ["copying", { key: "c", keyCode: 67, ctrlKey: true }],
    ["a shortcut with Alt", { key: "e", altKey: true }],
    ["a shortcut with the Windows key", { key: "e", metaKey: true }],
    ["a key an input method holds", { key: "n", keyCode: 229 }],
    ["a held key", { key: "1", repeat: true }],
  ])("on %s", (_what, { key, ...init }) => {
    render(<ComposerPreview />);
    press(key, init);
    expect(document.activeElement).toBe(document.body);
  });

  it("while macOS shortcuts with Control or Option+Command are pressed", () => {
    asMac();
    render(<ComposerPreview />);
    press("a", { ctrlKey: true });
    press("∫", { altKey: true, metaKey: true });
    expect(document.activeElement).toBe(document.body);
  });

  it.each([
    ["a text field", <input aria-label="other" />],
    ["a text area", <textarea aria-label="other" />],
    ["a select", <select aria-label="other" />],
  ])("in %s", (_what, field) => {
    render(
      <>
        {field}
        <ComposerPreview />
      </>,
    );
    focusOn(screen.getByLabelText("other"), "mouse");
    type("a");
    expect(document.activeElement).toBe(screen.getByLabelText("other"));
    expect(box().value).toBe("");
  });

  it("on a button reached with the keyboard", () => {
    render(
      <>
        <button>Copy</button>
        <ComposerPreview />
      </>,
    );
    focusOn(screen.getByText("Copy"), "keyboard");
    type("a");
    expect(document.activeElement).toBe(screen.getByText("Copy"));
  });

  it("on a button clicked once and later reached with the keyboard", () => {
    render(
      <>
        <button>Copy</button>
        <ComposerPreview />
      </>,
    );
    const copy = screen.getByText("Copy");
    focusOn(copy, "mouse");
    act(() => copy.blur());
    focusOn(copy, "keyboard");
    type("a");
    expect(document.activeElement).toBe(copy);
  });

  it("under an open dialog, even when nothing in it has the focus", () => {
    render(
      <>
        <ComposerPreview />
        <Dialog open onClose={() => {}} title="Sure?" closeLabel="Close" />
      </>,
    );
    act(() => (document.activeElement as HTMLElement).blur());
    type("a");
    press("v", { ctrlKey: true, keyCode: 86 });
    expect(document.activeElement).toBe(document.body);
  });

  it("under an open menu", () => {
    render(
      <>
        <ComposerPreview />
        <Menu label="More" items={[{ id: "a", label: "Archive", onSelect: () => {} }]} trigger={(props) => <button {...props}>open</button>} />
      </>,
    );
    fireEvent.click(screen.getByText("open"));
    act(() => (document.activeElement as HTMLElement).blur());
    type("a");
    expect(document.activeElement).toBe(document.body);
  });

  it("on the digits an approval card answers to, but not on the others", () => {
    const waiting = {
      id: "step-1",
      type: "approval",
      content: "",
      isComplete: false,
      approval: { id: "step-1", tool: "write_file", target: "notes.md", reason: "" },
    } as SearchStep;
    const onAnswer = vi.fn();
    render(
      <>
        <ComposerPreview />
        <ApprovalCard step={waiting} t={t} onAnswer={onAnswer} />
      </>,
    );
    act(() => (document.activeElement as HTMLElement).blur());
    // Its button is under More, so it gives no answer, and starts no message either.
    type("2");
    expect(onAnswer).not.toHaveBeenCalled();
    expect(box().value).toBe("");
    type("1");
    expect(onAnswer).toHaveBeenCalledExactlyOnceWith("step-1", "once");
    expect(document.activeElement).toBe(document.body);
    type("9 lives");
    expect(box().value).toBe("9 lives");
    expect(onAnswer).toHaveBeenCalledOnce();
  });
});

describe("in the app", () => {
  beforeEach(() => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    installFakeDraggyApi();
    vi.mocked(runAgentTurn).mockImplementation(() => new Promise(() => {}));
  });
  afterEach(() => {
    // Drafts live in memory, and the first chat has the same id in every test.
    for (const key of ["draft_new_chat", "draft_blank-default"]) updateDraft(key, () => ({ text: "", files: [] }));
    clearFakeDraggyApi();
    localStorage.clear();
  });

  async function openApp() {
    render(<App />);
    await waitFor(() => expect(box()).toBeTruthy(), FIRST_LOAD);
    await act(async () => new Promise((resolve) => setTimeout(resolve, 50)));
  }

  const inTheChat = () => waitFor(() => expect(box().placeholder).toBe(t("composerReply")));

  it("the first message of a new chat keeps the focus in the box", async () => {
    await openApp();
    act(() => box().focus());
    type("Hello there");
    press("Enter");
    await inTheChat();
    expect(document.activeElement).toBe(box());
    expect(box().value).toBe("");
    type("and more");
    expect(box().value).toBe("and more");
  });

  it("the Send button hands the focus back to the box", async () => {
    await openApp();
    act(() => box().focus());
    type("Hello there");
    const send = screen.getByRole("button", { name: t("send") });
    act(() => send.focus());
    fireEvent.click(send);
    await inTheChat();
    expect(document.activeElement).toBe(box());
  });

  const newChatButton = () => screen.getByRole("button", { name: new RegExp(`^${t("newDiscussion")}`) });
  const settings = () => screen.getByRole("button", { name: t("settings") });

  it.each([
    ["Ctrl+N in the box", () => (act(() => box().focus()), press("n", { ctrlKey: true }))],
    ["Ctrl+N with nothing focused", () => press("n", { ctrlKey: true })],
    ["Command+N on macOS", () => (asMac(), press("n", { metaKey: true }))],
    ["Ctrl+N on a button reached with the keyboard", () => (focusOn(settings(), "keyboard"), press("n", { ctrlKey: true }))],
    ["the New chat button and the mouse", () => (focusOn(newChatButton(), "mouse"), fireEvent.click(newChatButton()))],
    ["the New chat button and the keyboard", () => (focusOn(newChatButton(), "keyboard"), fireEvent.click(newChatButton()))],
  ])("a new chat opened with %s is ready to type in", async (_how, open) => {
    await openApp();
    act(() => box().focus());
    type("Hello there");
    press("Enter");
    await inTheChat();
    act(() => box().blur());
    await act(async () => void open());
    await waitFor(() => expect(box().placeholder).toBe(t("composerPlaceholder")));
    await waitFor(() => expect(document.activeElement).toBe(box()));
    type("hi");
    expect(box().value).toBe("hi");
  });

  it.each([
    ["Settings", async () => {
      fireEvent.click(settings());
      await waitFor(() => expect(box().closest("[inert]")).toBeTruthy());
    }],
    ["Talk", async () => {
      await act(async () => press(" ", { ctrlKey: true, shiftKey: true }));
      await waitFor(() => expect(box()).toBeNull());
    }],
  ])("Ctrl+N on the %s screen leads to a box ready to type in", async (_screen, leave) => {
    await openApp();
    await leave();
    await act(async () => press("n", { ctrlKey: true }));
    await waitFor(() => expect(document.activeElement).toBe(box()));
    type("hi");
    expect(box().value).toBe("hi");
  });

  it.each([
    ["empty space in the sidebar", () => document.querySelector<HTMLElement>("[data-region='sidebar']")!],
    ["a message", () => screen.getAllByText("Hello there").at(-1)!],
    ["empty space beside the messages", () => document.querySelector<HTMLElement>("[data-scroller]")!],
  ])("a click on %s leaves the next letter to the box", async (_where, target) => {
    await openApp();
    act(() => box().focus());
    type("Hello there");
    press("Enter");
    await inTheChat();
    act(() => box().blur());
    const clicked = target();
    fireEvent.pointerDown(clicked);
    // A browser hands the focus to the nearest element around the click that can hold it, or to none.
    act(() => clicked.closest<HTMLElement>("[tabindex]")?.focus());
    fireEvent.click(clicked);
    type("hi");
    expect(box().value).toBe("hi");
  });

  it("New chat goes on at the end of the draft that waits there", async () => {
    await openApp();
    act(() => box().focus());
    type("Fix the");
    box().setSelectionRange(0, 0);
    act(() => box().blur());
    await act(async () => press("n", { ctrlKey: true }));
    await waitFor(() => expect(document.activeElement).toBe(box()));
    type("m");
    expect(box().value).toBe("Fix them");
  });

  it("New chat under an open dialog leaves the focus in the dialog", async () => {
    await openApp();
    render(<Dialog open title="Question" closeLabel="Close" onClose={() => {}}><button>Yes</button></Dialog>);
    const dialog = await screen.findByRole("dialog", { name: "Question" });
    await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
    await act(async () => press("n", { ctrlKey: true }));
    await act(async () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
    expect(dialog.contains(document.activeElement)).toBe(true);
  });

  it("Settings keeps its keys", async () => {
    await openApp();
    fireEvent.keyDown(document.body, { key: ",", ctrlKey: true });
    await waitFor(() => expect(box().closest("[inert]")).toBeTruthy());
    act(() => (document.activeElement as HTMLElement).blur());
    type("a");
    expect(document.activeElement).not.toBe(box());
    expect(box().value).toBe("");
  });
});

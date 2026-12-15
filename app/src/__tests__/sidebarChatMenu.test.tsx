// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "../App";
import Sidebar, { type SidebarProps } from "../app/Sidebar";
import { SETTINGS_KEY } from "../storage";
import { placeInWindow } from "../ui/float";
import { translations } from "../translations";
import type { ChatSession } from "../types";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const view = { width: 1000, height: 600 };
const menu = { width: 240, height: 350 };
const row = (top: number) => ({ top, bottom: top + 24, left: 230, right: 254 });

describe("placeInWindow", () => {
  it("opens below the row when the whole menu fits there", () => {
    expect(placeInWindow(row(100), menu, view, "end")).toEqual({ top: 130, left: 14, maxHeight: 584 });
  });

  it("opens upward when the room is above", () => {
    const place = placeInWindow(row(500), menu, view, "end");
    expect(place.top).toBe(500 - 6 - 350);
  });

  it("shifts into the window without a scrollbar when neither side has room but the window does", () => {
    const place = placeInWindow(row(300), menu, view, "end");
    expect(place.top).toBe(8);
    expect(place.maxHeight).toBeGreaterThanOrEqual(menu.height);
  });

  it("scrolls only in a window shorter than the menu, and stays inside it", () => {
    const short = { width: 1000, height: 300 };
    const place = placeInWindow(row(150), menu, short, "end");
    expect(place).toEqual({ top: 8, left: 14, maxHeight: 284 });
  });

  it("keeps a wide menu inside the window horizontally", () => {
    expect(placeInWindow(row(100), { width: 400, height: 100 }, view, "end").left).toBe(8);
    expect(placeInWindow({ ...row(100), left: 900, right: 924 }, { width: 400, height: 100 }, view, "start").left).toBe(592);
  });
});

const sessions = [{ id: "s1", title: "Fix crash on boot", updatedAt: Date.now(), messages: [], workspaceId: "", isGenerating: false }] as ChatSession[];

function openMenu(props: Partial<SidebarProps> = {}) {
  render(
    <Sidebar
      mode="chat"
      codeHome={false}
      activeWorkspaceId=""
      projects={[]}
      runningSessionIds={[]}
      sessions={sessions}
      t={(k) => translations.en[k] || k}
      onSwitchMode={() => {}}
      onNewChat={() => {}}
      onNewProject={() => {}}
      onSelectChat={() => {}}
      onDeleteChat={() => {}}
      onExportChat={() => {}}
      onOpenSettings={() => {}}
      onSelectWorkspace={() => {}}
      onRemoveWorkspace={() => {}}
      open
      onToggleOpen={() => {}}
      {...props}
    />,
  );
  fireEvent.contextMenu(screen.getByText("Fix crash on boot"));
  return screen.getByRole("menu");
}

describe("Sidebar chat menu", () => {
  it("puts Import session right after the session export", () => {
    const onImportSession = vi.fn();
    const items = within(openMenu({ onImportSession })).getAllByRole("menuitem").map((item) => item.textContent);
    expect(items.indexOf(translations.en.importSession)).toBe(items.indexOf(translations.en.exportSession) + 1);
    fireEvent.click(screen.getByRole("menuitem", { name: translations.en.importSession }));
    expect(onImportSession).toHaveBeenCalledTimes(1);
  });

  it("shows the whole session export label with no line under it", () => {
    openMenu();
    const item = screen.getByRole("menuitem", { name: translations.en.exportSession });
    const label = screen.getByText(translations.en.exportSession);
    expect(item.textContent).toBe(translations.en.exportSession);
    expect(label.className).not.toMatch(/truncate|ellipsis|line-clamp/);
  });

  it("has no exportSessionHint text left in any language", () => {
    for (const strings of Object.values(translations)) expect(strings).not.toHaveProperty("exportSessionHint");
  });

  it("opens upward from a row at the bottom of the window, with no height cap", () => {
    vi.spyOn(window, "innerHeight", "get").mockReturnValue(600);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const box = this.getAttribute("aria-label") === translations.en.sessionActions ? row(560) : row(0);
      return { ...box, x: box.left, y: box.top, width: 24, height: 24, toJSON: () => box } as DOMRect;
    });
    vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockImplementation(function (this: HTMLElement) {
      return this.getAttribute("role") === "menu" ? 350 : 0;
    });
    const list = openMenu();
    expect(list.style.top).toBe(`${560 - 6 - 350}px`);
    expect(list.className).not.toContain("max-h-96");
  });
});

const en = translations.en;
const TEXT_ROWS = [
  [en.exportMarkdown, "md"],
  [en.exportHtml, "html"],
  [en.exportSession, "session"],
] as const;

describe("Copy and Export on the text export rows", () => {
  const onExportChat = vi.fn();
  const onCopyChat = vi.fn();
  const openWithCopy = () => openMenu({ onExportChat, onCopyChat });

  beforeEach(() => {
    onExportChat.mockReset();
    onCopyChat.mockReset();
  });

  it("puts separate squareish Copy and Export buttons on Markdown, HTML and session, never on PDF", () => {
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    const menu = openWithCopy();
    for (const [name] of TEXT_ROWS) {
      const row = within(menu).getByRole("menuitem", { name });
      expect(row.tagName).toBe("DIV");
      const buttons = within(row).getAllByRole("button");
      expect(buttons.map((button) => button.textContent)).toEqual([en.copy, en.exportChat]);
      for (const button of buttons) {
        expect(button.className).toContain("rounded-xs");
        expect(button.className).not.toContain("rounded-pill");
      }
      expect(buttons[0].parentElement?.className).toContain("gap-1.5");
    }
    const pdf = within(menu).getByRole("menuitem", { name: en.exportPdf });
    expect(pdf.tagName).toBe("BUTTON");
    expect(within(pdf).queryAllByRole("button")).toHaveLength(0);
    expect(menu.querySelector("button button")).toBeNull();
    expect(errors.mock.calls.flat().join(" ")).not.toMatch(/descendant|nested|validateDOMNesting/);
  });

  it("names each row by its label alone, so a reader hears the row and then its buttons", () => {
    const menu = openWithCopy();
    const row = within(menu).getByRole("menuitem", { name: en.exportSession });
    expect(screen.getByText(en.exportSession).className).not.toMatch(/truncate|ellipsis|line-clamp/);
    expect(row.querySelector(".menu-actions-label")).toBeTruthy();
  });

  it("lights a row and shows its buttons for keyboard focus only, so they clear when the pointer leaves", () => {
    const menu = openWithCopy();
    const row = within(menu).getByRole("menuitem", { name: en.exportMarkdown });
    const actions = within(row).getAllByRole("button")[0].parentElement!;
    expect(row.className).not.toMatch(/focus-within/);
    expect(actions.className).not.toMatch(/focus-within/);
    expect(row.className).toContain("focus-visible:bg-surface-raised");
    expect(row.className).toContain("has-[:focus-visible]:bg-surface-raised");
    expect(actions.className).toContain("group-focus-visible/menuitem:opacity-100");
    expect(actions.className).toContain("group-has-[:focus-visible]/menuitem:opacity-100");
  });

  it.each(TEXT_ROWS)("copies %s without saving a file, and closes the menu", (name, format) => {
    const menu = openWithCopy();
    const row = within(menu).getByRole("menuitem", { name });
    fireEvent.click(within(row).getByRole("button", { name: en.copy }));
    expect(onCopyChat).toHaveBeenCalledWith("s1", format);
    expect(onExportChat).not.toHaveBeenCalled();
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it.each(TEXT_ROWS)("exports %s from the Export button", (name, format) => {
    const menu = openWithCopy();
    const row = within(menu).getByRole("menuitem", { name });
    fireEvent.click(within(row).getByRole("button", { name: en.exportChat }));
    expect(onExportChat).toHaveBeenCalledTimes(1);
    expect(onExportChat).toHaveBeenCalledWith("s1", format);
    expect(onCopyChat).not.toHaveBeenCalled();
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it.each(TEXT_ROWS)("exports %s from a click anywhere else on the row", (name, format) => {
    openWithCopy();
    fireEvent.click(screen.getByText(name));
    expect(onExportChat).toHaveBeenCalledWith("s1", format);
    expect(onCopyChat).not.toHaveBeenCalled();
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("exports PDF from its plain row", () => {
    const menu = openWithCopy();
    fireEvent.click(within(menu).getByRole("menuitem", { name: en.exportPdf }));
    expect(onExportChat).toHaveBeenCalledWith("s1", "pdf");
  });

  it("keeps the keyboard working: arrows, Enter, digits and stepping into the buttons", () => {
    const menu = openWithCopy();
    const markdown = within(menu).getByRole("menuitem", { name: en.exportMarkdown });
    const html = within(menu).getByRole("menuitem", { name: en.exportHtml });
    expect(document.activeElement).toBe(markdown);

    fireEvent.keyDown(markdown, { key: "ArrowDown" });
    expect(document.activeElement).toBe(html);
    fireEvent.keyDown(html, { key: "ArrowUp" });
    expect(document.activeElement).toBe(markdown);

    const [copy, exportButton] = within(markdown).getAllByRole("button");
    fireEvent.keyDown(markdown, { key: "ArrowRight" });
    expect(document.activeElement).toBe(copy);
    fireEvent.keyDown(copy, { key: "ArrowRight" });
    expect(document.activeElement).toBe(exportButton);
    fireEvent.keyDown(exportButton, { key: "ArrowLeft" });
    fireEvent.keyDown(copy, { key: "ArrowLeft" });
    expect(document.activeElement).toBe(markdown);

    // Enter on a focused button is the button's own click, not the row's.
    fireEvent.keyDown(copy, { key: "Enter" });
    expect(onExportChat).not.toHaveBeenCalled();

    fireEvent.keyDown(markdown, { key: "Enter" });
    expect(onExportChat).toHaveBeenCalledWith("s1", "md");
    expect(onCopyChat).not.toHaveBeenCalled();
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("picks the export row by its digit, as the default export", () => {
    const menu = openWithCopy();
    fireEvent.keyDown(menu, { key: "2" });
    expect(onExportChat).toHaveBeenCalledWith("s1", "html");
  });

  it("closes on Escape without exporting or copying", () => {
    const menu = openWithCopy();
    fireEvent.keyDown(within(menu).getByRole("menuitem", { name: en.exportMarkdown }), { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(onExportChat).not.toHaveBeenCalled();
    expect(onCopyChat).not.toHaveBeenCalled();
  });
});

describe("copying an export from the chat menu in the app", () => {
  const chat: ChatSession = {
    id: "c1",
    title: "Refactor",
    messages: [
      { id: "u1", role: "user", content: "rename it" },
      { id: "a1", role: "assistant", content: "renamed", textContent: "renamed" },
    ],
    updatedAt: 1,
    isGenerating: false,
  };
  let bridge: Record<string, unknown>;
  let writeText: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    installFakeDraggyApi();
    bridge = window.draggy as unknown as Record<string, unknown>;
    Object.assign(bridge.db as object, { loadChats: async () => ({ success: true, chats: [chat] }), saveChat: async () => ({ success: true }) });
    bridge.exportChat = vi.fn(async () => ({ saved: true }));
    bridge.exportSession = vi.fn(async () => ({ saved: true }));
    bridge.sessionJson = vi.fn(async () => '{"id":"c1","title":"Refactor","messages":[]}');
    writeText = vi.fn(async () => undefined);
    Object.defineProperty(window.navigator, "clipboard", { value: { writeText }, configurable: true });
  });

  afterEach(() => {
    clearFakeDraggyApi();
    localStorage.clear();
    Reflect.deleteProperty(window.navigator, "clipboard");
  });

  async function rowOf(name: string) {
    render(<App />);
    fireEvent.contextMenu(await screen.findByText("Refactor", {}, FIRST_LOAD));
    return within(screen.getByRole("menu")).getByRole("menuitem", { name });
  }

  it.each([
    [en.exportMarkdown, "md", "# Refactor"],
    [en.exportHtml, "html", "<!doctype html>"],
  ] as const)("copies the same %s text that Export saves", async (name, ext, start) => {
    fireEvent.click(within(await rowOf(name)).getByRole("button", { name: en.copy }));
    await screen.findByText(en.exportCopied);
    expect(bridge.exportChat).not.toHaveBeenCalled();
    expect(writeText).toHaveBeenCalledTimes(1);
    const copied = writeText.mock.calls[0][0] as string;
    expect(copied.toLowerCase().startsWith(start.toLowerCase())).toBe(true);
    expect(copied).toContain("renamed");

    fireEvent.contextMenu(screen.getAllByText("Refactor")[0]);
    const row = within(screen.getByRole("menu")).getByRole("menuitem", { name });
    fireEvent.click(within(row).getByRole("button", { name: en.exportChat }));
    const saved = (bridge.exportChat as ReturnType<typeof vi.fn>).mock.calls[0][0];
    expect(saved).toMatchObject({ ext, content: copied });
  });

  it("copies the session archive's chat.json from main, with no save dialog", async () => {
    fireEvent.click(within(await rowOf(en.exportSession)).getByRole("button", { name: en.copy }));
    await screen.findByText(en.exportCopied);
    expect(bridge.sessionJson).toHaveBeenCalledWith({ chatId: "c1" });
    expect(writeText).toHaveBeenCalledWith('{"id":"c1","title":"Refactor","messages":[]}');
    expect(bridge.exportSession).not.toHaveBeenCalled();
    expect(bridge.exportChat).not.toHaveBeenCalled();
  });

  it("says the copy failed when main cannot read the session", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => {});
    bridge.sessionJson = vi.fn(async () => Promise.reject(new Error("That chat is not saved yet.")));
    fireEvent.click(within(await rowOf(en.exportSession)).getByRole("button", { name: en.copy }));
    await screen.findByText(en.exportCopyFailed);
    expect(writeText).not.toHaveBeenCalled();
  });

  it("imports a picked session as a new chat beside the old ones and opens it", async () => {
    const imported: ChatSession = {
      id: "c2",
      title: "Imported plan",
      messages: [{ id: "m1", role: "user", content: "plan the move" }],
      updatedAt: 2,
      isGenerating: false,
    };
    bridge.importSession = vi.fn(async () => ({ imported: true, chat: imported }));
    fireEvent.click(await rowOf(en.importSession));
    await waitFor(() => expect(bridge.importSession).toHaveBeenCalledWith({ workspaceId: expect.any(String) }));
    expect((await screen.findAllByText("Imported plan")).length).toBeGreaterThan(0);
    expect(screen.getAllByText("Refactor").length).toBeGreaterThan(0);
    expect(await screen.findByText("plan the move")).toBeTruthy();
  });

  it("says why a refused session was not imported", async () => {
    bridge.importSession = vi.fn(async () => ({ imported: false, reason: "newer" }));
    fireEvent.click(await rowOf(en.importSession));
    expect(await screen.findByText(en.importSessionNewer)).toBeTruthy();
  });

  it("still exports the session through the save dialog from the row", async () => {
    fireEvent.click(await rowOf(en.exportSession));
    await waitFor(() => expect(bridge.exportSession).toHaveBeenCalledWith({ chatId: "c1", defaultName: "Refactor" }));
    expect(writeText).not.toHaveBeenCalled();
  });
});

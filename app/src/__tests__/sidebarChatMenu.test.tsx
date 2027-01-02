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

const en = translations.en;

describe("Sidebar chat menu", () => {
  it("keeps the row menu short: one Export item and one Move item", () => {
    const items = within(openMenu({ onImportSession: () => {} })).getAllByRole("menuitem").map((item) => item.textContent);
    expect(items).toHaveLength(4);
    expect(items.slice(0, 3)).toEqual([en.exportEllipsis, en.sessionTagsEllipsis, en.moveToGroupEllipsis]);
    expect(items[3]).toContain(en.delete);
    expect(items).not.toContain(en.importSession);
    expect(items).not.toContain(en.newGroup);
  });

  it("shows how much of the chat's work is on screen, and changes it", () => {
    const onChangeChatView = vi.fn();
    const list = openMenu({ sessions: [{ ...sessions[0], view: "thinking" }], onChangeChatView });
    const views = within(list).getAllByRole("menuitemradio");
    expect(views.map((view) => [view.textContent, view.getAttribute("aria-checked")])).toEqual([
      [en.transcriptNormal, "false"],
      [en.transcriptThinking, "true"],
      [en.transcriptVerbose, "false"],
    ]);
    fireEvent.click(views[2]);
    expect(onChangeChatView).toHaveBeenCalledWith("verbose");
  });

  it("puts Import beside the view options, not in the row menu", () => {
    const onImportSession = vi.fn();
    openMenu({ onImportSession });
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    fireEvent.click(screen.getByRole("button", { name: en.importSession }));
    expect(onImportSession).toHaveBeenCalledTimes(1);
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

describe("the Export dialog", () => {
  const onExportChat = vi.fn();
  const onCopyChat = vi.fn();

  beforeEach(() => {
    onExportChat.mockReset();
    onCopyChat.mockReset();
  });

  function openDialog() {
    const menu = openMenu({ onExportChat, onCopyChat });
    fireEvent.click(within(menu).getByRole("menuitem", { name: en.exportEllipsis }));
    return screen.getByRole("dialog");
  }

  it("saves Markdown with everything in it by default", () => {
    const dialog = openDialog();
    fireEvent.click(within(dialog).getByRole("button", { name: en.save }));
    expect(onExportChat).toHaveBeenCalledWith("s1", "md", { steps: true, thinking: true });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("copies HTML without the tool calls when they are unticked", () => {
    const dialog = openDialog();
    fireEvent.click(within(dialog).getByRole("radio", { name: "HTML" }));
    fireEvent.click(within(dialog).getByLabelText(en.exportIncludeSteps));
    fireEvent.click(within(dialog).getByRole("button", { name: en.copy }));
    expect(onCopyChat).toHaveBeenCalledWith("s1", "html", { steps: false, thinking: true });
    expect(onExportChat).not.toHaveBeenCalled();
  });

  it("keeps the recipe and the session file under More", () => {
    const dialog = openDialog();
    fireEvent.click(within(dialog).getByRole("button", { name: en.exportSessionFile }));
    expect(onExportChat).toHaveBeenCalledWith("s1", "session", undefined);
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
    Object.assign(bridge.db as object, { loadChats: async () => ({ success: true, chats: [chat] }) });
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

  async function openExport() {
    render(<App />);
    fireEvent.contextMenu(await screen.findByText("Refactor", {}, FIRST_LOAD));
    fireEvent.click(within(screen.getByRole("menu")).getByRole("menuitem", { name: en.exportEllipsis }));
    return screen.getByRole("dialog");
  }

  it.each([
    ["Markdown", "md", "# Refactor"],
    ["HTML", "html", "<!doctype html>"],
  ] as const)("copies the same %s text that Save writes", async (name, ext, start) => {
    let dialog = await openExport();
    fireEvent.click(within(dialog).getByRole("radio", { name }));
    fireEvent.click(within(dialog).getByRole("button", { name: en.copy }));
    await screen.findByText(en.exportCopied);
    expect(bridge.exportChat).not.toHaveBeenCalled();
    expect(writeText).toHaveBeenCalledTimes(1);
    const copied = writeText.mock.calls[0][0] as string;
    expect(copied.toLowerCase().startsWith(start.toLowerCase())).toBe(true);
    expect(copied).toContain("renamed");

    fireEvent.contextMenu(screen.getAllByText("Refactor")[0]);
    fireEvent.click(within(screen.getByRole("menu")).getByRole("menuitem", { name: en.exportEllipsis }));
    dialog = screen.getByRole("dialog");
    fireEvent.click(within(dialog).getByRole("radio", { name }));
    fireEvent.click(within(dialog).getByRole("button", { name: en.save }));
    const saved = (bridge.exportChat as ReturnType<typeof vi.fn>).mock.calls[0][0];
    expect(saved).toMatchObject({ ext, content: copied });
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
    render(<App />);
    await screen.findByText("Refactor", {}, FIRST_LOAD);
    fireEvent.click(screen.getByRole("button", { name: en.importSession }));
    await waitFor(() => expect(bridge.importSession).toHaveBeenCalledWith({ workspaceId: expect.any(String) }));
    expect((await screen.findAllByText("Imported plan")).length).toBeGreaterThan(0);
    expect(screen.getAllByText("Refactor").length).toBeGreaterThan(0);
    expect(await screen.findByText("plan the move")).toBeTruthy();
  });

  it("says why a refused session was not imported", async () => {
    bridge.importSession = vi.fn(async () => ({ imported: false, reason: "newer" }));
    render(<App />);
    await screen.findByText("Refactor", {}, FIRST_LOAD);
    fireEvent.click(screen.getByRole("button", { name: en.importSession }));
    // An alert waits for the person to close it, unlike the short word after a copy.
    expect((await screen.findByText(en.importSessionNewer)).closest("[role=alert]")).toBeTruthy();
  });

  it("still exports the session through the save dialog", async () => {
    const dialog = await openExport();
    fireEvent.click(within(dialog).getByRole("button", { name: en.exportSessionFile }));
    await waitFor(() => expect(bridge.exportSession).toHaveBeenCalledWith({ chatId: "c1", defaultName: "Refactor" }));
    expect(writeText).not.toHaveBeenCalled();
  });

  it.each([
    ["Markdown", "exportChat"],
    ["HTML", "exportChat"],
    [en.exportSessionFile, "exportSession"],
  ])("says why a %s export was not saved", async (name, channel) => {
    bridge[channel] = vi.fn(async () => {
      throw new Error("Permission denied (os error 13)");
    });
    const dialog = await openExport();
    const format = within(dialog).queryByRole("radio", { name });
    if (format) fireEvent.click(format);
    fireEvent.click(within(dialog).getByRole("button", { name: format ? en.save : name }));
    expect(await screen.findByText(en.exportFailed.replace("{reason}", "Permission denied (os error 13)"))).toBeTruthy();
  });

  it("says nothing when the save dialog was cancelled", async () => {
    bridge.exportChat = vi.fn(async () => ({ saved: false }));
    const dialog = await openExport();
    fireEvent.click(within(dialog).getByRole("radio", { name: "Markdown" }));
    fireEvent.click(within(dialog).getByRole("button", { name: en.save }));
    await waitFor(() => expect(bridge.exportChat).toHaveBeenCalled());
    expect(screen.queryByRole("alert")).toBeNull();
  });
});

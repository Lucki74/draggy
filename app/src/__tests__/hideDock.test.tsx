// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "../App";
import { SETTINGS_KEY } from "../storage";
import { resetSessions } from "../terminal/terminalSessions";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import type { FakeApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";

/** The right sidebar opens on a page that lists what it can show, and can be put away with every tab kept. */

vi.mock("../terminal/xtermView", () => ({
  createTerminalView: vi.fn(async () => ({
    write: vi.fn(),
    focus: vi.fn(),
    fit: () => ({ cols: 90, rows: 25 }),
    size: () => ({ cols: 90, rows: 25 }),
    selection: () => "",
    dispose: vi.fn(),
  })),
}));

const PROJECT = "/projects/weather-cli";
const workspace = (id: string, name: string, kind: string, rootPath: string | null) => ({
  id, name, kind, rootPath, permissionMode: "ask", settings: {}, grants: [], createdAt: 0, updatedAt: 0,
});
const chat = (id: string, title: string, updatedAt: number) => ({
  id, title, updatedAt, workspaceId: "weather", isGenerating: false,
  messages: [{ id: `${id}-1`, role: "user", content: `Question in ${title}` }],
});

const HIDE = "Hide right sidebar (Ctrl+J)";
const SHOW = "Show right sidebar (Ctrl+J)";

let api: FakeApi;
let shellClose: ReturnType<typeof vi.fn>;

beforeEach(() => {
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
  localStorage.setItem("draggy_mode", "code");
  localStorage.setItem("draggy_workspace", "weather");
  api = installFakeDraggyApi();
  api.workspaces = [workspace("default", "", "chat", null), workspace("weather", "weather-cli", "project", PROJECT)];
  shellClose = vi.fn(async () => true);
  Object.assign(window.draggy!.shell, {
    open: async () => ({ success: true, id: "pty-1", shell: "bash" }),
    close: shellClose,
  });
  Object.assign(window.draggy!.git, {
    log: async () => ({ success: true, commits: [] }),
    changes: async () => ({ success: true, files: [] }),
  });
  Object.assign(window.draggy!.files, {
    list: async () => ({ success: true, entries: [{ name: "main.ts", path: `${PROJECT}/main.ts`, isDirectory: false, size: 3, modified: 0 }] }),
    read: async () => ({ success: true, content: "one", path: `${PROJECT}/main.ts`, size: 3, modified: 0 }),
  });
});

afterEach(() => {
  cleanup();
  resetSessions();
  clearFakeDraggyApi();
  localStorage.clear();
});

const dock = () => document.querySelector<HTMLElement>("[data-region=dock]");
const titleBar = () => within(document.querySelector<HTMLElement>("header.drag-region")!);
/** The dock's own tab row; the browser pane inside it has one too. */
const tabRow = () => within(within(dock()!).getByRole("tablist", { name: "Panes" }));
const tabNames = () => tabRow().getAllByRole("tab").map((tab) => tab.textContent);
const frontTab = () => tabRow().getByRole("tab", { selected: true }).textContent;
const closes = () => api.paneCalls.filter((call) => call === "closed").length;
const press = (key: string, more = {}) =>
  act(async () => void fireEvent.keyDown(window, { key, ctrlKey: true, shiftKey: true, ...more }));

const openMainFile = async () => {
  const row = await within(dock()!).findByRole("button", { name: /main\.ts/ });
  await act(async () => row.click());
};
const switchTo = async (title: string) => {
  await act(async () => screen.getByText(title).click());
  await screen.findByText(`Question in ${title}`);
};

/** Opens the app on the project with these chats, the newest one in front. */
async function openApp(...chats: ReturnType<typeof chat>[]) {
  Object.assign(window.draggy!.db, { loadChats: async () => ({ success: true, chats }) });
  render(<App />);
  await screen.findByRole("button", { name: /right sidebar/ }, FIRST_LOAD);
  if (chats.length) await screen.findByText(`Question in ${chats[0].title}`, undefined, FIRST_LOAD);
}

describe("hiding the right sidebar", () => {
  it.each([
    ["B", "Browser"],
    ["F", "Files"],
    ["D", "Review"],
    ["L", "Plan"],
  ])("Mod+Shift+%s opens the pane, hides the sidebar, and brings the same tabs back", async (key, name) => {
    await openApp(chat("one", "First", 2));
    await press(key === "B" ? "F" : "B");
    await press(key);
    const tabs = tabNames();
    expect(tabs).toHaveLength(2);
    expect(frontTab()).toContain(name);

    await press(key);
    expect(dock()).toBeNull();

    await press(key);
    expect(tabNames()).toEqual(tabs);
    expect(frontTab()).toContain(name);
  });

  it("brings another pane forward before it hides, and ignores a held key", async () => {
    await openApp(chat("one", "First", 2));
    await press("B");
    await press("F");
    await press("B");
    expect(frontTab()).toContain("Browser");
    await press("B", { repeat: true });
    expect(dock()).toBeTruthy();
  });

  it("keeps the browser and a running shell, and leaves the hidden tabs alone", async () => {
    await openApp(chat("one", "First", 2));
    await press("B");
    await press("T");
    await waitFor(() => expect(tabNames()).toHaveLength(2));
    const tabs = tabNames();

    await act(async () => titleBar().getByRole("button", { name: HIDE }).click());
    expect(dock()).toBeNull();
    // Nothing is in front now, so the close shortcut has nothing to close.
    await act(async () => void fireEvent.keyDown(window, { key: "\\", ctrlKey: true }));

    await act(async () => titleBar().getByRole("button", { name: SHOW }).click());
    expect(tabNames()).toEqual(tabs);
    expect(closes()).toBe(0);
    expect(shellClose).not.toHaveBeenCalled();
  });

  it("shows again for a link that opens the browser, and never hides for one", async () => {
    await openApp(chat("one", "First", 2));
    await press("B");
    await press("B");
    expect(dock()).toBeNull();

    await act(async () => api.browserPaneOpen.emit());
    expect(dock()).toBeTruthy();
    await act(async () => api.browserPaneOpen.emit());
    expect(dock()).toBeTruthy();
  });

  it("hides and shows from the title bar", async () => {
    await openApp(chat("one", "First", 2));
    await press("B");
    await act(async () => titleBar().getByRole("button", { name: HIDE }).click());
    expect(dock()).toBeNull();
    await act(async () => titleBar().getByRole("button", { name: SHOW }).click());
    expect(tabNames()).toEqual(["Browser"]);
  });

  it("hides a maximized tab too, and brings it back maximized", async () => {
    await openApp(chat("one", "First", 2));
    await press("B");
    await act(async () => within(dock()!).getByRole("button", { name: "Maximize" }).click());
    await act(async () => titleBar().getByRole("button", { name: HIDE }).click());
    expect(dock()).toBeNull();
    await act(async () => titleBar().getByRole("button", { name: SHOW }).click());
    expect(within(dock()!).getByRole("button", { name: "Restore" })).toBeTruthy();
  });

  it("opens from the command palette without ever hiding", async () => {
    await openApp(chat("one", "First", 2));
    for (let i = 0; i < 2; i++) {
      await act(async () => void fireEvent.keyDown(window, { key: "k", ctrlKey: true }));
      await act(async () => screen.getByRole("option", { name: /^Browser/ }).click());
      expect(frontTab()).toBe("Browser");
    }
  });

  it("hides in every chat, and a pane picked in one of them shows it in all", async () => {
    await openApp(chat("one", "First", 2), chat("two", "Second", 1));
    await press("B");
    await press("B");
    expect(dock()).toBeNull();

    await switchTo("Second");
    expect(dock()).toBeNull();
    await press("F");
    await openMainFile();
    expect(tabNames()).toEqual(["Browser", "Files", "main.ts"]);

    await switchTo("First");
    expect(titleBar().getByRole("button", { name: HIDE })).toBeTruthy();
  });

  it("does not come up in another chat with the file that was open", async () => {
    await openApp(chat("one", "First", 2), chat("two", "Second", 1));
    await press("F");
    await openMainFile();
    await act(async () => titleBar().getByRole("button", { name: HIDE }).click());

    await switchTo("Second");
    expect(dock()).toBeNull();

    await switchTo("First");
    await act(async () => titleBar().getByRole("button", { name: SHOW }).click());
    expect(tabNames()).toEqual(["Files", "main.ts"]);
    expect(frontTab()).toBe("main.ts");
  });

  it("shows the remembered panes when nothing says the sidebar was hidden", async () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en", openPanes: ["files", "browser"] }));
    await openApp(chat("one", "First", 2));
    expect(tabNames()).toEqual(["Files", "Browser"]);
  });
});

describe("the right sidebar with nothing open", () => {
  const entry = (name: RegExp) => within(dock()!).getByRole("button", { name });
  const show = () => act(async () => titleBar().getByRole("button", { name: SHOW }).click());

  it("opens on a list of everything it can show, with its keys", async () => {
    await openApp(chat("one", "First", 2));
    await show();

    const list = within(dock()!).getByRole("group", { name: "What do you want to open?" });
    const entries = within(list).getAllByRole("button");
    expect(entries.map((one) => one.querySelector("kbd")?.textContent)).toEqual(
      ["F", "D", "B", "T", "L"].map((key) => `Ctrl+Shift+${key}`),
    );
    for (const name of [/^Files/, /^Review/, /^Browser/, /^Terminal/, /^Plan/]) expect(entry(name)).toBeTruthy();
  });

  it.each([
    [/^Files/, "Files"],
    [/^Review/, "Review"],
    [/^Browser/, "Browser"],
    [/^Terminal/, "Terminal"],
  ])("opens %s in place of the list", async (name, tab) => {
    await openApp(chat("one", "First", 2));
    await show();
    await act(async () => entry(name).click());
    await waitFor(() => expect(tabNames()).toEqual([tab]));
  });

  it("puts the keyboard on the first entry, and the arrows move it", async () => {
    await openApp(chat("one", "First", 2));
    await show();
    await waitFor(() => expect(document.activeElement).toBe(entry(/^Files/)));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(document.activeElement).toBe(entry(/^Review/));
    // Plan has nothing to show yet, so the arrows skip it and come round.
    fireEvent.keyDown(document.activeElement!, { key: "End" });
    expect(document.activeElement).toBe(entry(/^Terminal/));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(document.activeElement).toBe(entry(/^Files/));
  });

  it("says why an entry cannot be opened, and offers a plan once there is one", async () => {
    const planned = { ...chat("two", "Second", 1), plan: [{ id: "p1", text: "Read the forecast", status: "todo" }] };
    await openApp(chat("one", "First", 2), planned);
    await show();
    expect(entry(/^Plan/)).toHaveProperty("disabled", true);
    expect(entry(/^Plan/).textContent).toContain("This chat has no plan yet.");

    await switchTo("Second");
    await show();
    await act(async () => entry(/^Plan/).click());
    expect(tabNames()).toEqual(["Plan"]);
  });

  it("in Chat, says a terminal needs a project and leaves out what only Code has", async () => {
    await openApp(chat("one", "First", 2));
    await act(async () => screen.getByRole("radio", { name: "Chat" }).click());
    await show();
    expect(entry(/^Terminal/)).toHaveProperty("disabled", true);
    expect(entry(/^Terminal/).textContent).toContain("Needs a project folder.");
    expect(within(dock()!).queryByRole("button", { name: /^(Review|Plan)/ })).toBeNull();
  });

  it("comes up beside the open tabs from +, and gives its place to what is picked", async () => {
    await openApp(chat("one", "First", 2));
    await press("F");
    const plus = () => act(async () => within(dock()!).getByRole("button", { name: "New tab" }).click());
    await plus();
    expect(tabNames()).toEqual(["Files", "New tab"]);

    // Looking at another tab leaves the page where it is.
    await act(async () => tabRow().getByRole("tab", { name: /Files/ }).click());
    expect(tabNames()).toEqual(["Files", "New tab"]);

    await plus();
    await act(async () => entry(/^Browser/).click());
    expect(tabNames()).toEqual(["Files", "Browser"]);
  });

  it("closes with its last tab, and opens on the list again", async () => {
    await openApp(chat("one", "First", 2));
    await press("B");
    await act(async () => within(dock()!).getByRole("button", { name: "Close pane Browser" }).click());
    expect(dock()).toBeNull();
    await show();
    expect(entry(/^Files/)).toBeTruthy();
  });

  it("keeps the transcript view in the chat's own menu", async () => {
    await openApp(chat("one", "First", 2));
    const pick = async (name: string) => {
      await act(async () => void fireEvent.contextMenu(screen.getByText("First")));
      return screen.getByRole("menuitemradio", { name });
    };
    await act(async () => (await pick("Verbose")).click());
    expect((await pick("Verbose")).getAttribute("aria-checked")).toBe("true");
    // The shortcut steps on from there, back to Normal.
    await act(async () => void fireEvent.keyDown(window, { key: "o", ctrlKey: true }));
    expect((await pick("Normal")).getAttribute("aria-checked")).toBe("true");
  });
});

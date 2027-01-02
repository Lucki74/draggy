// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "../App";
import { CHATS_KEY, flushSessionSaves, SETTINGS_KEY } from "../storage";
import { loadSettings } from "../app/settings";
import { page } from "../reload/reload";
import { ReloadGuard } from "../reload/ReloadGuard";
import { resetSessions } from "../terminal/terminalSessions";
import { finishAgentBlock, resetTerminalBus, startAgentBlock } from "../terminal/terminalBus";
import { applyTaskEvent, resetTaskStore } from "../tasks/taskStore";
import { translations } from "../translations";
import type { BackgroundTask } from "../types";
import { clearFakeDraggyApi, installFakeDraggyApi, type FakeApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";

/** The transcript view, the open panes and a hidden right sidebar hold for new chats, the other chats and after a restart. */

vi.mock("../terminal/xtermView", () => ({
  createTerminalView: async () => ({ write() {}, focus() {}, fit: () => ({ cols: 80, rows: 24 }), size: () => ({ cols: 80, rows: 24 }), selection: () => "", dispose() {} }),
}));

const text = translations.en;
const place = { name: "", permissionMode: "auto", settings: {}, grants: [], createdAt: 0, updatedAt: 0 };
const project = { ...place, id: "bikes", name: "bike-counts", kind: "project", rootPath: "/projects/bikes", permissionMode: "acceptEdits" };

/** Two chats of one place. The newest opens first, and its reply has two steps for the Verbose view to open. */
function saveChats(workspaceId: string) {
  const chat = (id: string, updatedAt: number, plan?: unknown) => ({
    id, title: `Chat ${id}`, updatedAt, workspaceId, plan,
    messages: [
      { id: `${id}-u`, role: "user", content: "Do fewer people cycle in the rain?" },
      {
        id: `${id}-a`, role: "assistant", content: "Yes.",
        steps: ["Compare weekdays.", "Leave March out."].map((content, at) => ({ id: `${id}-s${at}`, type: "thinking", content, isComplete: true, thoughtTime: 3 })),
      },
    ],
  });
  const plan = [{ id: "one", text: "Count the trips", status: "todo" }];
  localStorage.setItem(CHATS_KEY, JSON.stringify([chat("first", 2, plan), chat("second", 1, plan)]));
}

let api: FakeApi;
let openShell: ReturnType<typeof vi.fn>;
/** The files in the project's folder. */
let onDisk: string[] = [];
/** Goes on across restarts, so a tab of an earlier run never fits a new shell. */
let shells = 0;

function install() {
  api = installFakeDraggyApi();
  api.workspaces = [{ ...place, id: "default", kind: "chat", rootPath: null }, project];
  const bridge = (window as unknown as { draggy: Record<string, Record<string, unknown> | undefined> }).draggy;
  bridge.db = undefined;
  openShell = vi.fn(async () => ({ success: true, id: `shell-${++shells}`, shell: "bash" }));
  bridge.shell!.open = openShell;
  bridge.tasks = { onEvent: () => () => {}, list: async () => ({ success: true, tasks: [] }), forget: async () => ({ success: true }) };
  Object.assign(bridge.git!, { log: async () => ({ success: true, commits: [] }), changes: async () => ({ success: true, files: [] }), branches: async () => ({ success: true, branches: [] }) });
  Object.assign(bridge.files!, {
    list: async () => ({ success: true, entries: onDisk.map((name) => ({ name, path: name, isDirectory: false, size: 9, modified: 1 })) }),
    read: async (_: string, path: string) => (onDisk.includes(path) ? { success: true, path, text: `About ${path}` } : { success: false, error: "gone" }),
  });
  bridge.chats!.folder = async (id: string) => ({ success: true, path: `/chats/${id}` });
}

beforeEach(() => {
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
  install();
});

afterEach(async () => {
  cleanup();
  // A save still waiting would write this test's chats into the next one.
  await flushSessionSaves();
  resetSessions();
  // Both remember chats and commands outside the window; a chat deleted in one test is back in the next.
  resetTaskStore();
  resetTerminalBus();
  clearFakeDraggyApi();
  localStorage.clear();
});

async function open(mode: "chat" | "code") {
  localStorage.setItem("draggy_mode", mode);
  localStorage.setItem("draggy_workspace", mode === "code" ? "bikes" : "default");
  render(
    <>
      <ReloadGuard />
      <App />
    </>,
  );
  await screen.findByRole("button", { name: /right sidebar/ }, FIRST_LOAD);
  await screen.findAllByText("Yes.", undefined, FIRST_LOAD);
}

/** Quits the app once its saves have landed, and starts it again. Only what was saved is left. */
async function restart(mode: "chat" | "code") {
  await act(() => flushSessionSaves());
  cleanup();
  await flushSessionSaves();
  resetSessions();
  resetTaskStore();
  resetTerminalBus();
  install();
  await open(mode);
}

const sidebar = () => within(document.querySelector<HTMLElement>("[data-region=sidebar]")!);
const chatMenu = (title: string) => act(async () => void fireEvent.contextMenu(sidebar().getByText(title)));

async function pickView(name: string) {
  await chatMenu("Chat first");
  await act(async () => screen.getByRole("menuitemradio", { name }).click());
}

/** The view a chat's menu checks. */
async function shownView(title = "Chat second") {
  await chatMenu(title);
  const on = screen.getAllByRole("menuitemradio").find((one) => one.getAttribute("aria-checked") === "true");
  const name = on?.textContent;
  fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
  return name;
}

const goTo = (title: string) => act(async () => sidebar().getByText(title).click());
const press = (key: string) => act(async () => void fireEvent.keyDown(window, { key, ctrlKey: true, shiftKey: true }));
const sidebarButton = (name: string) => screen.getByRole("button", { name: `${name} (Ctrl+J)` });
const toggle = (name: string) => act(async () => sidebarButton(name).click());

const newChat = (mode: "chat" | "code") => act(async () => void screen.getAllByRole("button", { name: new RegExp(`^${mode === "code" ? text.newSession : text.newDiscussion}`) })[0].click());
const pane = (title: string) => screen.queryByRole("button", { name: `${text.closePane} ${title}` });
const paneShows = (title: string) => waitFor(() => expect(pane(title)).toBeTruthy());

describe("the transcript view", () => {
  beforeEach(() => saveChats("default"));

  it("is Normal for someone who never picked one", async () => {
    await open("chat");
    expect(await shownView()).toBe(text.transcriptNormal);
    expect(screen.queryByText("Compare weekdays.")).toBeNull();
  });

  it.each([[text.transcriptThinking], [text.transcriptVerbose]])("%s stays in another chat, in a new one and after a restart", async (view) => {
    const thought = "Compare weekdays.";
    await open("chat");
    await pickView(view);
    expect(screen.getAllByText(thought).length).toBeGreaterThan(0);
    await goTo("Chat second");
    expect(await shownView()).toBe(view);
    await newChat("chat");
    expect(screen.queryByText("Yes.")).toBeNull();
    expect(await shownView()).toBe(view);
    await restart("chat");
    expect(await shownView()).toBe(view);
    expect(screen.getAllByText(thought).length).toBeGreaterThan(0);
    expect(loadSettings().transcriptView).toBeTruthy();
  });

  it("goes back to Normal and stays there", async () => {
    await open("chat");
    await pickView(text.transcriptVerbose);
    await pickView(text.transcriptNormal);
    await restart("chat");
    expect(await shownView()).toBe(text.transcriptNormal);
  });

  it("keeps the view an older version saved with a chat until one is picked", async () => {
    const chats = JSON.parse(localStorage.getItem(CHATS_KEY)!);
    localStorage.setItem(CHATS_KEY, JSON.stringify([{ ...chats[0], view: "verbose" }, chats[1]]));
    await open("chat");
    expect(await shownView("Chat first")).toBe(text.transcriptVerbose);
    await pickView(text.transcriptNormal);
    expect(await shownView("Chat first")).toBe(text.transcriptNormal);
  });
});

describe("the panes", () => {
  beforeEach(() => saveChats("bikes"));

  it.each([
    [text.projectFiles, "F"],
    [text.diffPane, "D"],
    [text.browser, "B"],
    [text.terminal, "T"],
    [text.plan, "L"],
  ])("%s stays open in another chat and after a restart, until it is closed", async (title, key) => {
    await open("code");
    expect(pane(title)).toBeNull();
    await press(key);
    await paneShows(title);
    await goTo("Chat second");
    await paneShows(title);
    await restart("code");
    await paneShows(title);

    await act(async () => pane(title)!.click());
    expect(pane(title)).toBeNull();
    await goTo("Chat second");
    expect(pane(title)).toBeNull();
    await restart("code");
    expect(pane(title)).toBeNull();
  });

  it("bring back the tabs of open files after a restart, without the one whose file is gone", async () => {
    onDisk = ["README.md", "notes.md", "trips.csv"];
    await open("code");
    await press("T");
    await paneShows(text.terminal);
    await press("F");
    for (const file of onDisk) {
      await act(async () => screen.getByRole("tab", { name: text.projectFiles }).click());
      await act(async () => (await screen.findByText(file, { selector: "[data-region=dock] *" })).click());
      await paneShows(file);
    }
    await act(async () => screen.getByRole("tab", { name: "notes.md" }).click());

    onDisk = ["README.md", "notes.md"];
    await restart("code");
    await paneShows("README.md");
    await paneShows(text.terminal);
    await paneShows(text.projectFiles);
    expect(screen.getByRole("tab", { name: "notes.md" }).getAttribute("aria-selected")).toBe("true");
    expect(pane("trips.csv")).toBeNull();
    expect(document.querySelector("[data-toast-host]")?.textContent ?? "").toBe("");

    await act(async () => screen.getByRole("tab", { name: text.projectFiles }).click());
    await act(async () => (await screen.findByText("notes.md", { selector: "[role=tabpanel] *" })).click());
    expect(screen.getByRole("tab", { name: "notes.md" }).getAttribute("aria-selected")).toBe("true");

    await act(async () => pane("README.md")!.click());
    await act(async () => pane("notes.md")!.click());
    await restart("code");
    await paneShows(text.projectFiles);
    expect(pane("README.md")).toBeNull();
    expect(pane("notes.md")).toBeNull();
  });

  it("bring back the tabs of a project's files when a chat was on screen last", async () => {
    onDisk = ["README.md"];
    await open("code");
    await press("F");
    await act(async () => (await screen.findByText("README.md", { selector: "[data-region=dock] *" })).click());
    await paneShows("README.md");
    await act(async () => screen.getByRole("radio", { name: "Chat" }).click());
    await waitFor(() => expect(pane("README.md")).toBeNull());
    await restart("code");
    await paneShows("README.md");
  });

  it("keep a chat's file out of the next chat, and leave no name behind once the chat is deleted", async () => {
    saveChats("default");
    onDisk = ["README.md"];
    await open("chat");
    await press("F");
    await act(async () => (await screen.findByText("README.md", { selector: "[data-region=dock] *" })).click());
    await paneShows("README.md");
    await waitFor(() => expect(localStorage.getItem("draggy_open_files")).toContain("README.md"));
    await goTo("Chat second");
    await waitFor(() => expect(pane("README.md")).toBeNull());
    await chatMenu("Chat first");
    await act(async () => screen.getByRole("menuitem", { name: new RegExp(`^${text.delete}`) }).click());
    await act(async () => within(screen.getByRole("dialog")).getByRole("button", { name: new RegExp(`^${text.delete}`) }).click());
    await waitFor(() => expect(sidebar().queryByText("Chat first")).toBeNull());
    expect(localStorage.getItem("draggy_open_files")).not.toContain("README.md");
  });

  it("read a chat's file again on the way back to it, with the Files pane closed", async () => {
    saveChats("default");
    onDisk = ["README.md"];
    const inFolder = vi.fn();
    Object.assign(window.draggy!.files!, {
      read: async (folder: string, path: string) => {
        inFolder(folder);
        return folder.startsWith("chat:") ? { success: true, path, text: `About ${path}` } : { success: false, error: "no folder" };
      },
    });
    await open("chat");
    for (const title of ["Chat first", "Chat second"]) {
      await goTo(title);
      await press("F");
      await act(async () => (await screen.findByText("README.md", { selector: "[role=tabpanel] *" })).click());
      await paneShows("README.md");
      await act(async () => pane(text.projectFiles)!.click());
    }
    inFolder.mockClear();
    await goTo("Chat first");
    await waitFor(() => expect(inFolder).toHaveBeenLastCalledWith("chat:first"));
    const remembered = JSON.parse(localStorage.getItem("draggy_open_files")!) as [string, unknown][];
    expect(remembered.map(([folder]) => folder).sort()).toEqual(["chat:first", "chat:second"]);
  });

  it("stay in a new session, with the last one picked in front and one shell for the project", async () => {
    await open("code");
    await press("T");
    await paneShows(text.terminal);
    await press("F");
    await newChat("code");
    await paneShows(text.terminal);
    await paneShows(text.projectFiles);
    expect(screen.getByRole("tab", { name: new RegExp(text.projectFiles) }).getAttribute("aria-selected")).toBe("true");
    expect(openShell).toHaveBeenCalledTimes(1);
  });

  it("that were closed in another chat are closed in this one too", async () => {
    await open("code");
    await press("F");
    await goTo("Chat second");
    await act(async () => pane(text.projectFiles)!.click());
    await goTo("Chat first");
    expect(pane(text.projectFiles)).toBeNull();
  });

  it("the app opened by itself stay with their chat", async () => {
    await open("code");
    await act(async () => api.browserPaneOpen.emit());
    await paneShows(text.browser);
    await goTo("Chat second");
    expect(pane(text.browser)).toBeNull();
    await goTo("Chat first");
    expect(pane(text.browser)).toBeTruthy();
    await restart("code");
    expect(pane(text.browser)).toBeNull();
  });

  it("keep a terminal that was closed and opened again, in a chat that still has the closed one's tab", async () => {
    await open("code");
    await press("T");
    await paneShows(text.terminal);
    await goTo("Chat second");
    await paneShows(text.terminal);
    await act(async () => pane(text.terminal)!.click());
    await press("T");
    await paneShows(text.terminal);
    await goTo("Chat first");
    await paneShows(text.terminal);
    expect(loadSettings().openPanes).toEqual(["terminal"]);
  });

  it("come back after a reload, which closes an idle shell and starts no other one before the page goes", async () => {
    await open("code");
    await press("T");
    await paneShows(text.terminal);
    const close = vi.fn(async () => ({ success: true }));
    Object.assign(window.draggy!.shell!, { busy: async () => [], close });
    const load = vi.spyOn(page, "load").mockImplementation(() => {});
    await act(async () => void fireEvent.keyDown(window, { key: "r", ctrlKey: true }));
    await waitFor(() => expect(load).toHaveBeenCalledOnce());
    await act(async () => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(close).toHaveBeenCalledExactlyOnceWith(`shell-${shells}`);
    expect(openShell).toHaveBeenCalledTimes(1);
    load.mockRestore();

    await restart("code");
    await paneShows(text.terminal);
    expect(openShell).toHaveBeenCalledTimes(1);
    expect(screen.getAllByRole("button", { name: `${text.closePane} ${text.terminal}` })).toHaveLength(1);
  });

  it.each([
    ["the shortcut", () => press("T")],
    [
      "the start page",
      async () => {
        await act(async () => screen.getByRole("button", { name: text.browserNewTab }).click());
        await act(async () => within(document.querySelector<HTMLElement>("[data-start-page]")!).getByRole("button", { name: new RegExp(text.terminal) }).click());
      },
    ],
    [
      "the command palette",
      async () => {
        await act(async () => void fireEvent.keyDown(window, { key: "k", ctrlKey: true }));
        fireEvent.change(await screen.findByRole("combobox"), { target: { value: text.terminal } });
        await act(async () => (await screen.findByRole("option", { name: new RegExp(`^${text.terminal}`) })).click());
      },
    ],
  ])("start a new shell from %s when the open one has ended", async (_way, openTerminal) => {
    const ended = new Set<(event: { id: string; exitCode: number }) => void>();
    const bridge = (window as unknown as { draggy: Record<string, Record<string, unknown>> }).draggy;
    bridge.shell.onExit = (callback: (event: { id: string; exitCode: number }) => void) => {
      ended.add(callback);
      return () => void ended.delete(callback);
    };
    await open("code");
    await press("T");
    await paneShows(text.terminal);
    act(() => ended.forEach((tell) => tell({ id: `shell-${shells}`, exitCode: 0 })));
    await paneShows(`${text.terminal} (${text.terminalExited})`);
    await openTerminal();
    await waitFor(() => expect(openShell).toHaveBeenCalledTimes(2));
    await paneShows(`${text.terminal} 2`);
  });

  it("name the chat a command of the agent belongs to, unless it is the one on screen", async () => {
    await open("code");
    await press("T");
    await paneShows(text.terminal);
    act(() => {
      startAgentBlock({ id: "a", command: "npm test", chatId: "first" });
      finishAgentBlock("a", { status: "done", exitCode: 0 });
      startAgentBlock({ id: "b", command: "npm run dev", chatId: "second" });
      startAgentBlock({ id: "c", command: "ls", chatId: "deleted" });
    });
    const shown = () => [...document.querySelectorAll(".terminal-agent-block")].map((block) => [block.querySelector("code")!.textContent, block.querySelector(".terminal-agent-chat")?.textContent]);
    expect(shown()).toEqual([["npm test", undefined], ["npm run dev", "From the chat “Chat second”"], ["ls", undefined]]);

    await goTo("Chat second");
    await paneShows(text.terminal);
    expect(shown()).toEqual([["npm test", "From the chat “Chat first”"], ["npm run dev", undefined], ["ls", undefined]]);
  });

  it("name the chat a background task belongs to, unless it is the one on screen", async () => {
    await open("code");
    await press("T");
    await paneShows(text.terminal);
    const task = (chatId: string, command: string, startedAt: number): BackgroundTask => ({
      uid: `${chatId}/t1`, id: "t1", chatId, command, shell: "bash", mode: "pipe", status: "exited", exitCode: 0, signal: null, startedAt, endedAt: startedAt + 1000, canInput: false, lastLine: "", error: null,
    });
    act(() => {
      for (const one of [task("first", "npm test", 3), task("second", "npm run dev", 2), task("deleted", "ls", 1)]) applyTaskEvent({ type: "started", chatId: one.chatId, task: one });
    });
    await act(async () => screen.getByRole("tab", { name: text.tasksTab }).click());
    const shown = () => [...document.querySelectorAll(".terminal-task")].map((row) => [row.querySelector("code")!.textContent, row.querySelector(".terminal-agent-chat")?.textContent]);
    expect(shown()).toEqual([["npm test", undefined], ["npm run dev", "From the chat “Chat second”"], ["ls", undefined]]);

    await goTo("Chat second");
    await paneShows(text.terminal);
    expect(shown()).toEqual([["npm test", "From the chat “Chat first”"], ["npm run dev", undefined], ["ls", undefined]]);
  });

  it("forget a terminal that cannot start, so it is said once", async () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en", openPanes: ["terminal"] }));
    openShell.mockResolvedValue({ success: false, unavailable: true });
    await open("code");
    await waitFor(() => expect(loadSettings().openPanes).toEqual([]));
    await goTo("Chat second");
    expect(openShell).toHaveBeenCalledTimes(1);
  });

  it("of Code are left out of Chat and kept for later", async () => {
    saveChats("default");
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en", openPanes: ["diff", "terminal", "files"] }));
    await open("chat");
    await paneShows(text.projectFiles);
    expect(pane(text.diffPane)).toBeNull();
    expect(openShell).not.toHaveBeenCalled();
    expect(loadSettings().openPanes).toEqual(["diff", "terminal", "files"]);
  });
});

describe("a hidden right sidebar", () => {
  beforeEach(() => saveChats("bikes"));

  it("stays hidden in another chat and after a restart, and comes back with its panes", async () => {
    await open("code");
    await press("F");
    await toggle(text.hideRightSidebar);
    await goTo("Chat second");
    expect(pane(text.projectFiles)).toBeNull();
    await restart("code");
    expect(pane(text.projectFiles)).toBeNull();

    await toggle(text.showRightSidebar);
    await paneShows(text.projectFiles);
    await goTo("Chat second");
    await paneShows(text.projectFiles);
    await restart("code");
    await paneShows(text.projectFiles);
  });

  it("starts the remembered terminal only once it shows", async () => {
    await open("code");
    await press("T");
    await paneShows(text.terminal);
    await toggle(text.hideRightSidebar);
    await restart("code");
    expect(openShell).not.toHaveBeenCalled();
    await toggle(text.showRightSidebar);
    await paneShows(text.terminal);
    expect(openShell).toHaveBeenCalledTimes(1);
  });

  it("shows for a clicked link in that chat alone, and is hidden again after a restart", async () => {
    await open("code");
    await press("F");
    await toggle(text.hideRightSidebar);
    await act(async () => api.browserPaneOpen.emit());
    await paneShows(text.browser);
    await goTo("Chat second");
    expect(sidebarButton(text.showRightSidebar)).toBeTruthy();
    await goTo("Chat first");
    expect(pane(text.browser)).toBeTruthy();
    await restart("code");
    expect(sidebarButton(text.showRightSidebar)).toBeTruthy();
  });
});

it("reads damaged choices as never picked", () => {
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ transcriptView: "loud", openPanes: ["files", "files", "terminal:7", 3], dockHidden: "no" }));
  expect(loadSettings().transcriptView).toBeUndefined();
  expect(loadSettings().openPanes).toEqual(["files"]);
  expect(loadSettings().dockHidden).toBe(false);
});

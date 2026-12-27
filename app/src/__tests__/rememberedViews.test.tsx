// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "../App";
import { CHATS_KEY, SETTINGS_KEY } from "../storage";
import { loadSettings } from "../app/settings";
import { resetSessions } from "../terminal/terminalSessions";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi, type FakeApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";

/** What someone picks in the Views menu holds for new chats, for the other chats and after a restart. */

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

function install() {
  api = installFakeDraggyApi();
  api.workspaces = [{ ...place, id: "default", kind: "chat", rootPath: null }, project];
  const bridge = (window as unknown as { draggy: Record<string, Record<string, unknown> | undefined> }).draggy;
  bridge.db = undefined;
  let shells = 0;
  openShell = vi.fn(async () => ({ success: true, id: `shell-${++shells}`, shell: "bash" }));
  bridge.shell!.open = openShell;
  Object.assign(bridge.git!, { log: async () => ({ success: true, commits: [] }), diff: async () => ({ success: true, diff: "" }), branches: async () => ({ success: true, branches: [] }) });
  bridge.chats!.folder = async (id: string) => ({ success: true, path: `/chats/${id}` });
}

beforeEach(() => {
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
  install();
});

afterEach(() => {
  cleanup();
  resetSessions();
  clearFakeDraggyApi();
  localStorage.clear();
});

async function open(mode: "chat" | "code") {
  localStorage.setItem("draggy_mode", mode);
  localStorage.setItem("draggy_workspace", mode === "code" ? "bikes" : "default");
  render(<App />);
  await screen.findByRole("button", { name: /^Views/ }, FIRST_LOAD);
  await screen.findAllByText("Yes.", undefined, FIRST_LOAD);
}

/** Quits the app and starts it again. Only what was saved is left. */
async function restart(mode: "chat" | "code") {
  cleanup();
  resetSessions();
  install();
  await open(mode);
}

async function pick(role: "menuitem" | "menuitemradio", name: string) {
  fireEvent.click(screen.getByRole("button", { name: /^Views/ }));
  const item = screen.getAllByRole(role).find((one) => one.textContent?.startsWith(name));
  expect(item, name).toBeTruthy();
  await act(async () => item!.click());
}

function shownView() {
  fireEvent.click(screen.getByRole("button", { name: /^Views/ }));
  const on = screen.getAllByRole("menuitemradio").find((one) => one.getAttribute("aria-checked") === "true");
  const name = on?.textContent;
  fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
  return name;
}

async function goTo(title: string) {
  const sidebar = document.querySelector<HTMLElement>("[data-region=sidebar]")!;
  await act(async () => within(sidebar).getByText(title).click());
}

const newChat = (mode: "chat" | "code") => act(async () => void screen.getAllByRole("button", { name: new RegExp(`^${mode === "code" ? text.newSession : text.newDiscussion}`) })[0].click());
const pane = (title: string) => screen.queryByRole("button", { name: `${text.closePane} ${title}` });
const paneShows = (title: string) => waitFor(() => expect(pane(title)).toBeTruthy());

describe("the transcript view", () => {
  beforeEach(() => saveChats("default"));

  it("is Normal for someone who never picked one", async () => {
    await open("chat");
    expect(shownView()).toBe(text.transcriptNormal);
    expect(screen.queryByText("Compare weekdays.")).toBeNull();
  });

  it.each([[text.transcriptThinking], [text.transcriptVerbose]])("%s stays in another chat, in a new one and after a restart", async (view) => {
    const thought = "Compare weekdays.";
    await open("chat");
    await pick("menuitemradio", view);
    expect(screen.getAllByText(thought).length).toBeGreaterThan(0);
    await goTo("Chat second");
    expect(shownView()).toBe(view);
    await newChat("chat");
    expect(screen.queryByText("Yes.")).toBeNull();
    expect(shownView()).toBe(view);
    await restart("chat");
    expect(shownView()).toBe(view);
    expect(screen.getAllByText(thought).length).toBeGreaterThan(0);
    expect(loadSettings().transcriptView).toBeTruthy();
  });

  it("goes back to Normal and stays there", async () => {
    await open("chat");
    await pick("menuitemradio", text.transcriptVerbose);
    await pick("menuitemradio", text.transcriptNormal);
    await restart("chat");
    expect(shownView()).toBe(text.transcriptNormal);
  });

  it("keeps the view an older version saved with a chat until one is picked", async () => {
    const chats = JSON.parse(localStorage.getItem(CHATS_KEY)!);
    localStorage.setItem(CHATS_KEY, JSON.stringify([{ ...chats[0], view: "verbose" }, chats[1]]));
    await open("chat");
    expect(shownView()).toBe(text.transcriptVerbose);
    await pick("menuitemradio", text.transcriptNormal);
    expect(shownView()).toBe(text.transcriptNormal);
  });
});

describe("the panes", () => {
  beforeEach(() => saveChats("bikes"));

  it.each([
    ["Files", text.projectFiles, text.projectFiles],
    ["Diff", text.openDiff, text.diffPane],
    ["Browser", text.browser, text.browser],
    ["Terminal", text.terminal, text.terminal],
    ["Plan", text.plan, text.plan],
  ])("%s stays open in another chat and after a restart, until it is closed", async (_name, item, title) => {
    await open("code");
    expect(pane(title)).toBeNull();
    await pick("menuitem", item);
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

  it("stay in a new session, with the last one picked in front and one shell for the project", async () => {
    await open("code");
    await pick("menuitem", text.terminal);
    await paneShows(text.terminal);
    await pick("menuitem", text.projectFiles);
    await newChat("code");
    await paneShows(text.terminal);
    await paneShows(text.projectFiles);
    expect(screen.getByRole("tab", { name: new RegExp(text.projectFiles) }).getAttribute("aria-selected")).toBe("true");
    expect(openShell).toHaveBeenCalledTimes(1);
  });

  it("that were closed in another chat are closed in this one too", async () => {
    await open("code");
    await pick("menuitem", text.projectFiles);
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

it("reads damaged choices as never picked", () => {
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ transcriptView: "loud", openPanes: ["files", "files", "terminal:7", 3] }));
  expect(loadSettings().transcriptView).toBeUndefined();
  expect(loadSettings().openPanes).toEqual(["files"]);
});

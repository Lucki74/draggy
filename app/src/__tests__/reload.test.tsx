// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import App from "../App";
import { runAgentTurn } from "../agent/agentLoop";
import { keepDraftFiles, readDraft, updateDraft } from "../chat/composerDrafts";
import { askToReload, isReloadKey, page, providePageInPane } from "../reload/reload";
import { ReloadGuard } from "../reload/ReloadGuard";
import { holdReload, whileUnfinished } from "../reload/unfinished";
import { SETTINGS_KEY, flushSessionSaves } from "../storage";
import { openSession, resetSessions } from "../terminal/terminalSessions";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import type { ChatSession, Message } from "../types";

vi.mock("../agent/agentLoop", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../agent/agentLoop")>();
  return { ...actual, runAgentTurn: vi.fn(actual.runAgentTurn) };
});

/** The line each terminal's cursor is on, as its screen would show it. */
let cursorLine = "";
vi.mock("../terminal/xtermView", () => ({
  createTerminalView: async () => ({ write() {}, focus() {}, fit: () => null, size: () => ({ cols: 80, rows: 24 }), selection: () => "", cursorLine: () => cursorLine, dispose() {} }),
}));

const en = translations.en;
const load = vi.fn();
let stops: (() => void)[] = [];
let fake: ReturnType<typeof installFakeDraggyApi>;

const settle = () => act(async () => new Promise((resolve) => setTimeout(resolve, 30)));
const press = async (keys: KeyboardEventInit = { key: "r", ctrlKey: true }, target: Element = document.body) => {
  const free = fireEvent.keyDown(target, keys);
  await settle();
  return free;
};
const system = (userAgent: string) => vi.spyOn(navigator, "userAgent", "get").mockReturnValue(userAgent);

beforeEach(() => {
  load.mockReset();
  vi.spyOn(page, "load").mockImplementation(load);
  system("Mozilla/5.0 (X11; Linux x86_64)");
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
  fake = installFakeDraggyApi();
});

afterEach(async () => {
  stops.forEach((stop) => stop());
  stops = [];
  cleanup();
  await flushSessionSaves();
  clearFakeDraggyApi();
  localStorage.clear();
  sessionStorage.clear();
  vi.restoreAllMocks();
});

describe("the reload key", () => {
  const key = (keys: KeyboardEventInit) => new KeyboardEvent("keydown", keys);

  it("is Command+R on a Mac, and Ctrl+R or F5 elsewhere", () => {
    expect(isReloadKey(key({ key: "r", metaKey: true }), true)).toBe(true);
    expect(isReloadKey(key({ key: "r", ctrlKey: true }), true)).toBe(false);
    expect(isReloadKey(key({ key: "F5" }), true)).toBe(false);
    expect(isReloadKey(key({ key: "R", ctrlKey: true, shiftKey: true }), false)).toBe(true);
    expect(isReloadKey(key({ key: "F5" }), false)).toBe(true);
    expect(isReloadKey(key({ key: "r" }), false)).toBe(false);
    expect(isReloadKey(key({ key: "r", ctrlKey: true, altKey: true }), false)).toBe(false);
  });

  it("is the R key's place on a layout without Latin letters, and the letter R on any other", () => {
    const russian = { key: "к", code: "KeyR" };
    expect(isReloadKey(key({ ...russian, ctrlKey: true }), false)).toBe(true);
    expect(isReloadKey(key({ ...russian, metaKey: true }), true)).toBe(true);
    expect(isReloadKey(key(russian), false)).toBe(false);
    expect(isReloadKey(key({ key: "е", code: "KeyT", ctrlKey: true }), false)).toBe(false);
    // Dvorak has its R where others have O, and types P with the R key.
    expect(isReloadKey(key({ key: "r", code: "KeyO", ctrlKey: true }), false)).toBe(true);
    expect(isReloadKey(key({ key: "p", code: "KeyR", ctrlKey: true }), false)).toBe(false);
  });

  it("reloads at once and asks nothing when nothing would be lost", async () => {
    render(<ReloadGuard />);
    expect(await press()).toBe(false);
    expect(load).toHaveBeenCalledOnce();
    expect(screen.queryByText(en.reloadHeld)).toBeNull();
  });

  it("reloads once however long it is held", async () => {
    render(<ReloadGuard />);
    await press();
    for (let repeat = 0; repeat < 5; repeat++) expect(await press({ key: "r", ctrlKey: true, repeat: true })).toBe(false);
    expect(load).toHaveBeenCalledOnce();
  });

  it("stays with a shell, which searches its history with Ctrl+R, but not on a Mac", async () => {
    render(
      <>
        <ReloadGuard />
        <div className="xterm">
          <textarea aria-label="shell" />
        </div>
      </>,
    );
    const shell = screen.getByLabelText("shell");
    expect(await press({ key: "r", ctrlKey: true }, shell)).toBe(true);
    expect(load).not.toHaveBeenCalled();
    system("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)");
    await press({ key: "r", metaKey: true }, shell);
    expect(load).toHaveBeenCalledOnce();
  });

  it("reloads the browser pane's page while that pane has the keys, and Draggy otherwise", async () => {
    render(
      <>
        <ReloadGuard />
        <input aria-label="address" />
        <input aria-label="chat" />
      </>,
    );
    const reload = vi.fn();
    stops.push(providePageInPane({ holds: (element) => element === screen.getByLabelText("address"), nativeShown: () => true, reload }));
    await press(undefined, screen.getByLabelText("address"));
    expect(reload).toHaveBeenCalledOnce();
    expect(load).not.toHaveBeenCalled();
    vi.spyOn(document, "hasFocus").mockReturnValue(true);
    await press(undefined, screen.getByLabelText("chat"));
    expect(reload).toHaveBeenCalledOnce();
    expect(load).toHaveBeenCalledOnce();
  });

  it("comes from the menu or the page itself while the native page has the keys", async () => {
    let fromSystem = () => {};
    Object.assign(window.draggy!, { onReloadKey: (callback: () => void) => ((fromSystem = callback), () => {}) });
    render(<ReloadGuard />);
    const reload = vi.fn();
    stops.push(providePageInPane({ holds: () => false, nativeShown: () => true, reload }));
    const focused = vi.spyOn(document, "hasFocus").mockReturnValue(false);
    fromSystem();
    await settle();
    expect(reload).toHaveBeenCalledOnce();
    expect(load).not.toHaveBeenCalled();
    focused.mockReturnValue(true);
    fromSystem();
    await settle();
    expect(load).toHaveBeenCalledOnce();
  });
});

describe("a reload that would cut something off", () => {
  it("doesn't reload, names what is unfinished, and ends it only when told to", async () => {
    render(<ReloadGuard />);
    const end = vi.fn();
    stops.push(holdReload({ list: () => ["terminal", "terminal"], end }), holdReload({ list: () => ["reply"] }));
    await press();
    expect(load).not.toHaveBeenCalled();
    expect(end).not.toHaveBeenCalled();
    expect(screen.getByText(en.reloadHeld)).toBeTruthy();
    expect(screen.getByText(`${en.terminal} (2), ${en.unfinishedReply}`)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: en.reloadAnyway }));
    await settle();
    expect(end).toHaveBeenCalledOnce();
    expect(load).toHaveBeenCalledOnce();
  });

  it("asks about a terminal only while a program runs in it, and closes an idle one", async () => {
    let busy: string[] | Error | undefined = ["pty-1"];
    const close = vi.fn(async () => ({ success: true }));
    let opened = 0;
    Object.assign(window.draggy!, {
      shell: {
        open: async () => ({ success: true, id: `pty-${++opened}`, shell: "bash" }),
        busy: async () => {
          if (busy instanceof Error) throw busy;
          return busy;
        },
        close,
        onData: () => () => {},
        onExit: () => () => {},
      },
    });
    render(<ReloadGuard />);
    await openSession("default", undefined, undefined);
    await openSession("default", undefined, undefined);
    stops.push(resetSessions);

    await press();
    expect(screen.getByText(en.reloadHeld)).toBeTruthy();
    expect(screen.getByText(en.terminal)).toBeTruthy();

    // Nobody can say what runs in them, so both count.
    for (busy of [new Error("no answer"), undefined]) {
      await press();
      expect(screen.getByText(`${en.terminal} (2)`)).toBeTruthy();
    }
    expect(load).not.toHaveBeenCalled();
    expect(close).not.toHaveBeenCalled();

    busy = [];
    await press();
    expect(load).toHaveBeenCalledOnce();
    expect(close.mock.calls).toEqual([["pty-1"], ["pty-2"]]);
  });

  it("asks on Windows unless the shell is at its prompt, since a loop or a cmdlet starts no program", async () => {
    system("Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
    const open = async () => ({ success: true, id: "pty-1", shell: "powershell" });
    Object.assign(window.draggy!, { shell: { open, busy: async () => [], close: async () => ({ success: true }), onData: () => () => {}, onExit: () => () => {} } });
    render(<ReloadGuard />);
    await openSession("default", undefined, undefined);
    stops.push(resetSessions);
    await settle();

    // Enter was pressed after `Start-Sleep 600`: the cursor waits below the prompt.
    cursorLine = "";
    await press();
    expect(screen.getByText(en.reloadHeld)).toBeTruthy();
    expect(load).not.toHaveBeenCalled();

    cursorLine = "PS C:\\Users\\you> Start-Sl";
    await press();
    expect(load).toHaveBeenCalledOnce();
  });

  it("asks the same from the command palette", async () => {
    render(<ReloadGuard />);
    stops.push(holdReload({ list: () => ["download"] }));
    askToReload();
    expect(await screen.findByText(en.reloadHeld)).toBeTruthy();
    expect(load).not.toHaveBeenCalled();
  });

  it("asks no more once the work is done, whether it went well or not", async () => {
    render(<ReloadGuard />);
    let fail = (_: Error) => {};
    const work = whileUnfinished("download", new Promise((_, reject) => (fail = reject)));
    await press();
    expect(load).not.toHaveBeenCalled();
    fail(new Error("offline"));
    await expect(work).rejects.toThrow("offline");
    await press();
    expect(load).toHaveBeenCalledOnce();
  });
});

describe("the app after a reload", () => {
  const chat = (id: string, title: string, updatedAt: number): ChatSession => ({
    id,
    workspaceId: "default",
    title,
    updatedAt,
    isGenerating: false,
    messages: [{ id: `${id}-1`, role: "user", content: `words of ${title}` }],
  });

  function open() {
    const { draggy } = window as unknown as { draggy: { db: object } };
    const values = new Map<string, string>();
    Object.assign(draggy.db, {
      loadChats: async () => ({ success: true, chats: [chat("new", "Newest", 2), chat("old", "Older", 1)] }),
      get: async (key: string) => ({ success: true, value: values.get(key) ?? null }),
      set: async (key: string, value: string) => (values.set(key, value), { success: true }),
    });
    localStorage.setItem("draggy_mode", "chat");
    localStorage.setItem("draggy_workspace", "default");
    return mount();
  }
  const mount = () =>
    render(
      <>
        <ReloadGuard />
        <App />
      </>,
    );
  const row = (title: string) =>
    vi.waitFor(() => {
      const found = [...document.querySelectorAll<HTMLElement>("[data-session-row]")].find((each) => each.textContent?.includes(title));
      expect(found).toBeTruthy();
      return found!;
    });
  const box = () => document.querySelector("form textarea") as HTMLTextAreaElement;

  it("opens the same chat with the same draft and its files", async () => {
    const before = open();
    fireEvent.click(await row("Older"));
    await screen.findByText("words of Older");
    const file = { name: "plan.txt", type: "text/plain", content: "plan" };
    act(() => updateDraft("draft_old", () => ({ files: [file] })));
    // The page's memory is gone once it loads, so only what is saved by then comes back.
    let saved: string[] = [];
    let files = new Map();
    load.mockImplementation(() => {
      saved = Object.values({ ...localStorage });
      files = new Map(fake.draftFiles);
    });
    fireEvent.change(box(), { target: { value: "half a thought, just typed" } });
    fireEvent.keyDown(box(), { key: "r", ctrlKey: true });
    await vi.waitFor(() => expect(load).toHaveBeenCalledOnce());
    expect(saved).toContain("half a thought, just typed");

    act(() => updateDraft("draft_old", () => ({ files: [] })));
    await keepDraftFiles();
    before.unmount();
    fake.draftFiles = files;
    mount();
    expect(await screen.findByText("words of Older")).toBeTruthy();
    expect(box().value).toBe("half a thought, just typed");
    await vi.waitFor(() => expect(readDraft("draft_old").files.map((each) => each.name)).toEqual(["plan.txt"]));
  });

  it("keeps a file attached just before quitting", async () => {
    let quit = async () => {};
    Object.assign(window.draggy!, { onBeforeQuit: (save: () => Promise<void>) => ((quit = save), () => {}) });
    render(<ReloadGuard />);
    fake.draftFiles.clear();
    const store = window.draggy!.chats!.saveDraftFiles;
    let written = () => {};
    const disk = new Promise<void>((resolve) => (written = resolve));
    Object.assign(window.draggy!.chats!, { saveDraftFiles: async (...args: Parameters<typeof store>) => (await disk, store(...args)) });
    act(() => updateDraft("draft_old", () => ({ files: [{ name: "plan.txt", type: "text/plain", content: "plan" }] })));
    const quitting = quit();
    setTimeout(written, 20);
    await quitting;
    expect([...fake.draftFiles.values()].flat().map((each) => each.name)).toEqual(["plan.txt"]);
  });

  it("opens on the newest chat when it was closed and started again", async () => {
    const before = open();
    fireEvent.click(await row("Older"));
    await screen.findByText("words of Older");
    before.unmount();
    mount();
    await row("Older");
    expect(screen.queryByText("words of Older")).toBeNull();
  });

  it("starts a new chat when it opens in another project", async () => {
    vi.mocked(runAgentTurn).mockImplementation(() => new Promise(() => {}));
    const before = open();
    const base = { name: "", settings: {}, grants: [], createdAt: 0, updatedAt: 0, permissionMode: "auto" };
    const workspaces = [
      { ...base, id: "default", kind: "chat", rootPath: null },
      { ...base, id: "site", name: "site", kind: "project", rootPath: "/p/site" },
    ];
    Object.assign(window.draggy!.workspaces!, { list: async () => ({ success: true, workspaces }) });
    fireEvent.click(await row("Older"));
    await screen.findByText("words of Older");
    localStorage.setItem("draggy_mode", "code");
    localStorage.setItem("draggy_workspace", "site");
    fireEvent(window, new Event("beforeunload"));
    before.unmount();

    mount();
    await vi.waitFor(() => expect(box()).toBeTruthy());
    await settle();
    fireEvent.change(box(), { target: { value: "for the site" } });
    await act(async () => void fireEvent.submit(box().closest("form") as HTMLFormElement));
    await vi.waitFor(() => expect(runAgentTurn).toHaveBeenCalled());
    const [request] = vi.mocked(runAgentTurn).mock.calls.at(-1)!;
    expect(request.workspaceId).toBe("site");
    expect(request.chatId).not.toBe("old");
    expect(request.messages.map((message) => message.content).join()).not.toContain("words of Older");
  });

  it("doesn't cut a reply off without asking", async () => {
    vi.mocked(runAgentTurn).mockImplementation(() => new Promise(() => {}));
    open();
    fireEvent.click(await row("Older"));
    await screen.findByText("words of Older");
    fireEvent.change(box(), { target: { value: "go on" } });
    await act(async () => void fireEvent.submit(box().closest("form") as HTMLFormElement));
    await vi.waitFor(() => expect(runAgentTurn).toHaveBeenCalled());
    await press();
    expect(load).not.toHaveBeenCalled();
    expect(screen.getByText(en.reloadHeld)).toBeTruthy();
    expect(screen.getByText(en.unfinishedReply)).toBeTruthy();
  });

  it("keeps a reply it cuts off as a stopped one, which can be continued", async () => {
    const kept = new Map<string, Message>();
    const save = async (saved: { messages?: Message[]; changed?: { message: Message }[] }) => {
      for (const message of saved.messages ?? saved.changed?.map((one) => one.message) ?? []) kept.set(message.id, message);
      return { success: true };
    };
    vi.mocked(runAgentTurn).mockImplementation((_, host) => {
      host.onSteps([{ id: "words", type: "text", content: "One two three", isComplete: false }]);
      return new Promise(() => {});
    });
    let saveAll = async () => {};
    Object.assign(window.draggy!, { onBeforeQuit: (save: () => Promise<void>) => ((saveAll = save), () => {}), saveAll: () => saveAll() });
    open();
    Object.assign(window.draggy!.db!, { saveChat: save, saveMessages: save });
    fireEvent.click(await row("Older"));
    await screen.findByText("words of Older");
    fireEvent.change(box(), { target: { value: "go on" } });
    await act(async () => void fireEvent.submit(box().closest("form") as HTMLFormElement));
    await vi.waitFor(() => expect(runAgentTurn).toHaveBeenCalled());
    let atLoad: Message[] = [];
    load.mockImplementation(() => void (atLoad = [...kept.values()]));
    await press();
    await act(async () => screen.getByRole("button", { name: en.reloadAnyway }).click());
    await vi.waitFor(() => expect(load).toHaveBeenCalledOnce());
    expect(atLoad.find((message) => message.role === "assistant")).toMatchObject({ stopped: true, content: "One two three" });
  });
});

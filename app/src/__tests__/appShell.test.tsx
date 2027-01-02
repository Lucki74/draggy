// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "../App";
import AppShell from "../app/AppShell";
import { defaultSettings } from "../app/settings";
import { SETTINGS_KEY } from "../storage";
import { allTools } from "../tools/registry";
import { translations } from "../translations";
import { putOff } from "../updates/offer";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import type { FakeApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";
import { runAgentTurn } from "../agent/agentLoop";

vi.mock("../agent/agentLoop", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../agent/agentLoop")>();
  return { ...actual, runAgentTurn: vi.fn(actual.runAgentTurn) };
});

/** The shell around every screen: the settings overlay that has to stay mounted and opaque. */

describe("the app shell", () => {
  let api: FakeApi;

  beforeEach(() => {
    localStorage.setItem(
      SETTINGS_KEY,
      JSON.stringify({ modelName: "qwen3:8b", language: "en" }),
    );
    api = installFakeDraggyApi();
  });

  afterEach(() => {
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  /** The overlay wrapping the settings page, found from inside it: icons carry aria-hidden of their
   * own, so the attribute alone is not enough. */
  async function settingsOverlay() {
    const inside = (await screen.findAllByText("Appearance"))[0];
    return inside.closest("[aria-hidden]");
  }

  it("keeps the settings panel mounted while the chat is showing", async () => {
    render(<App />);

    // A model pull lives in that component, and unmounting it aborted the pull
    // the moment anyone looked at anything else.
    const overlay = await settingsOverlay();
    expect(overlay).toBeTruthy();
    expect(overlay?.getAttribute("aria-hidden")).toBe("true");
  });

  it("paints the overlay so the composer cannot show through it", async () => {
    render(<App />);
    await screen.findAllByText("Appearance");

    // The state the bug was visible in: settings open, over the chat.
    await act(async () => screen.getByRole("button", { name: "Settings" }).click());

    const overlay = await settingsOverlay();
    expect(overlay?.getAttribute("aria-hidden")).toBe("false");

    // 1.2.1 left this transparent and unlayered, and the chat's composer was
    // painted through the bottom of the settings page.
    expect(overlay?.className).toContain("bg-[var(--bg-base)]");
    expect(overlay?.className).toContain("z-20");
  });

  it("shows a problem over the chat, and in the middle of the window while the settings are open", async () => {
    Object.assign(window.draggy!.db!, { loadChats: async () => ({ success: true, chats: [] }) });
    render(<AppShell model="qwen3:8b" settings={defaultSettings} settingsProblem="a reason" onDismissSettingsProblem={() => {}} onUpdateSettings={() => {}} onSelectModel={() => {}} />);
    await settingsOverlay();
    const overTheChat = () => screen.getByText(/a reason/).closest<HTMLElement>("[data-toast-host]")!.style.width !== "";
    expect(overTheChat()).toBe(true);

    await act(async () => screen.getByRole("button", { name: "Settings" }).click());

    expect(overTheChat()).toBe(false);
  });

  it("hides the overlay without unmounting it", async () => {
    render(<App />);
    const overlay = await settingsOverlay();

    expect(overlay?.getAttribute("aria-hidden")).toBe("true");
    expect(overlay?.className).toContain("invisible");
    expect(overlay?.className).toContain("bg-[var(--bg-base)]");
  });

  it.each([
    ["Ctrl+,", { ctrlKey: true }],
    ["Cmd+,", { metaKey: true }],
  ])("opens settings with %s, even from the composer", async (_name, modifier) => {
    render(<App />);
    const overlay = await settingsOverlay();
    // The settings page can be on screen before the chat's composer is.
    const composer = await waitFor(() => {
      const found = document.querySelector("form textarea");
      expect(found).toBeTruthy();
      return found!;
    });

    fireEvent.keyDown(composer, { key: ",", code: "Comma", ...modifier });

    expect(overlay?.getAttribute("aria-hidden")).toBe("false");
  });

  describe("Ctrl+J", () => {
    const chat = { id: "trips", title: "Trips", updatedAt: 1, messages: [{ id: "u", role: "user", content: "Do fewer people cycle in the rain?" }] };
    const dock = () => document.querySelector("[data-region=dock]");
    const press = async (key: KeyboardEventInit = {}) => {
      const event = new KeyboardEvent("keydown", { key: "j", code: "KeyJ", ctrlKey: true, bubbles: true, cancelable: true, ...key });
      await act(async () => void (document.activeElement ?? document.body).dispatchEvent(event));
      return event;
    };
    const openChat = async () => {
      Object.assign(window.draggy!.db!, { loadChats: async () => ({ success: true, chats: [chat] }) });
      render(<App />);
      await screen.findByText(chat.messages[0].content);
      // The text is on screen a moment before the key's listener knows of this chat.
      await act(async () => {});
    };

    it("opens the right sidebar, hides it without losing its tabs, and brings them back", async () => {
      await openChat();
      await press();
      expect(screen.getByRole("tab", { name: translations.en.browserNewTab })).toBeTruthy();
      await press({ key: "B", code: "KeyB", shiftKey: true });
      expect(await screen.findByRole("tab", { name: translations.en.browser }, FIRST_LOAD)).toBeTruthy();
      await press();
      expect(dock()).toBeNull();
      await press();
      expect(screen.getByRole("tab", { name: translations.en.browser })).toBeTruthy();
    });

    it("works on a Cyrillic keyboard, and a held key does not make it flicker", async () => {
      await openChat();
      await press({ key: "о" });
      expect(dock()).toBeTruthy();
      const repeated = await press({ key: "о", repeat: true });
      expect(dock()).toBeTruthy();
      expect(repeated.defaultPrevented).toBe(true);
    });

    it("puts the caret in the message box when the sidebar goes with the focus in it", async () => {
      await openChat();
      await press();
      act(() => screen.getByRole("tab", { name: translations.en.browserNewTab }).focus());
      await press();
      await waitFor(() => expect(document.activeElement).toBe(document.querySelector("textarea[data-chat-box]")));
    });

    it("does nothing in the settings, and keeps the web view's own use of the key away", async () => {
      await openChat();
      await act(async () => screen.getByRole("button", { name: "Settings" }).click());
      const event = await press();
      expect(event.defaultPrevented).toBe(true);
      expect(dock()).toBeNull();
    });
  });

  it("counts a routine from the moment it is switched on", async () => {
    const paused = { id: "r1", name: "Digest", prompt: "Summarise the repo", schedule: "every day at 9", workspaceId: "w1", enabled: false, createdAt: 1, lastRunAt: 1 };
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en", routines: [paused] }));
    const before = Date.now();
    render(<App />);
    await screen.findAllByText("Appearance");
    await act(async () => screen.getByRole("button", { name: "Settings" }).click());
    await act(async () => screen.getByRole("button", { name: translations.en.routinesPage }).click());
    await act(async () => screen.getByRole("switch", { name: `${translations.en.routineEnabled}: Digest` }).click());

    const [saved] = JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? "{}").routines;
    expect(saved).toMatchObject({ enabled: true, lastRunAt: 1 });
    expect(saved.activeSince).toBeGreaterThanOrEqual(before);
  });

  it("puts the app behind Settings out of reach, and gives the focus back on closing", async () => {
    render(<App />);
    const overlay = await settingsOverlay();
    const composer = await waitFor(() => {
      const found = document.querySelector<HTMLElement>("form textarea");
      expect(found).toBeTruthy();
      return found!;
    });
    act(() => composer.focus());
    // From the palette, so that its own field isn't mistaken for where the user was.
    fireEvent.keyDown(composer, { key: "k", ctrlKey: true });
    const palette = await screen.findByRole("combobox", { name: translations.en.commandPalettePlaceholder });
    expect(document.activeElement).toBe(palette);
    fireEvent.change(palette, { target: { value: `${translations.en.settings}: ${translations.en.appearance}` } });
    await act(async () => void fireEvent.keyDown(palette, { key: "Enter" }));

    expect(overlay?.getAttribute("aria-hidden")).toBe("false");
    expect(composer.closest("[inert]")).toBeTruthy();
    expect(document.querySelector("[data-region='sidebar']")?.closest("[inert]")).toBeTruthy();
    expect(overlay?.closest("[inert]")).toBeNull();
    expect(overlay?.contains(document.activeElement)).toBe(true);

    await act(async () => void fireEvent.keyDown(document.activeElement!, { key: "Escape" }));
    expect(overlay?.getAttribute("aria-hidden")).toBe("true");
    expect(composer.closest("[inert]")).toBeNull();
    expect(document.activeElement).toBe(composer);
  });

  it("hears its shortcuts on a Cyrillic keyboard", async () => {
    render(<App />);
    const overlay = await settingsOverlay();
    fireEvent.keyDown(document.body, { key: "л", code: "KeyK", ctrlKey: true });
    const palette = await screen.findByRole("combobox", { name: translations.en.commandPalettePlaceholder });
    await act(async () => void fireEvent.keyDown(palette, { key: "Escape" }));
    await act(async () => void fireEvent.keyDown(document.body, { key: "б", code: "Comma", ctrlKey: true }));
    expect(overlay?.getAttribute("aria-hidden")).toBe("false");
  });

  it("doesn't open Settings behind a dialog", async () => {
    render(<App />);
    const overlay = await settingsOverlay();
    fireEvent.keyDown(document.body, { key: "/", ctrlKey: true });
    await screen.findByRole("dialog", { name: translations.en.keyboardShortcuts });
    fireEvent.keyDown(document.activeElement!, { key: ",", ctrlKey: true });
    expect(overlay?.getAttribute("aria-hidden")).toBe("true");
  });

  it.each([true, false])("starts a routine that is due unless the settings cannot be read (%s)", async (settingsUnread) => {
    const routine = {
      id: "daily",
      name: "Daily report",
      prompt: "Report on the open issues.",
      schedule: "every day at 9",
      cron: "0 9 * * *",
      workspaceId: "default",
      permissionMode: "plan" as const,
      enabled: true,
      createdAt: 0,
      lastRunAt: null,
      lastStatus: null,
      lastChatId: null,
    };
    const onUpdateSettings = vi.fn();
    const settings = { ...defaultSettings, routines: [routine] };
    render(<AppShell model="qwen3:8b" settings={settings} settingsUnread={settingsUnread} onUpdateSettings={onUpdateSettings} onSelectModel={() => {}} />);
    await settingsOverlay();
    await act(async () => void (await new Promise((resolve) => setTimeout(resolve, 100))));

    expect(onUpdateSettings.mock.calls.length > 0).toBe(!settingsUnread);
  });

  it("registers MCP tools when a server is switched on", async () => {
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" });

    const serverState = {
      id: "context7",
      status: "ready",
      error: null,
      tools: [
        {
          name: "query-docs",
          qualifiedName: "context7__query_docs",
          description: "Search docs",
          inputSchema: { properties: {}, required: [] },
        },
      ],
    };

    await act(async () => api.mcp.emit({ servers: [serverState] }));

    expect(allTools().map((tool) => tool.name)).toContain("context7__query_docs");
  });
  it("opens on Providers when the splash hands over there", async () => {
    render(<App />);
    const overlay = await settingsOverlay();
    expect(overlay?.getAttribute("aria-hidden")).toBe("true");

    await act(async () => api.bootOpen.emit("providers"));
    expect(overlay?.getAttribute("aria-hidden")).toBe("false");
    expect(await screen.findByText("On this computer")).toBeTruthy();
  });

  it("opens on Providers with no local model at all", async () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "", language: "en" }));
    render(<App />);
    const overlay = await settingsOverlay();
    expect(overlay?.getAttribute("aria-hidden")).toBe("true");

    await act(async () => api.bootOpen.emit("providers"));
    expect(overlay?.getAttribute("aria-hidden")).toBe("false");
    expect(await screen.findByText("On this computer")).toBeTruthy();
  });

});

describe("the chat and code switch", () => {
  beforeEach(() => {
    localStorage.setItem(
      SETTINGS_KEY,
      JSON.stringify({ modelName: "qwen3:8b", language: "en" }),
    );
    installFakeDraggyApi();
  });

  afterEach(() => {
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  it("opens on Chat, with the chat side's screens", async () => {
    render(<App />);

    const chat = await screen.findByRole("radio", { name: "Chat" });
    expect(chat.getAttribute("aria-checked")).toBe("true");
    expect(screen.getByRole("radio", { name: "Code" }).getAttribute("aria-checked")).toBe("false");
    // Talk is offered from the sidebar only; the empty chat no longer repeats it.
    expect(screen.getAllByRole("button", { name: /talk/i })).toHaveLength(1);
    // A project in Chat needs a name only, so nothing here asks for a folder.
    expect(screen.getByRole("button", { name: /new project/i })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /open a folder/i })).toBeNull();
  });

  const pressNew = () => act(async () => void fireEvent.keyDown(document.activeElement ?? document.body, { key: "n", code: "KeyN", ctrlKey: true }));

  it("opens the folder window with Ctrl+N in Code without a project, as the row beside it says", async () => {
    const pickFolder = vi.fn(async () => ({ success: false, cancelled: true }));
    Object.assign(window.draggy!.workspaces!, { pickFolder });
    render(<App />);
    await act(async () => (await screen.findByRole("radio", { name: "Code" })).click());
    await pressNew();
    expect(pickFolder).toHaveBeenCalledOnce();
  });

  it("closes the search with Ctrl+N and puts the caret in the new chat's box", async () => {
    render(<App />);
    const box = await waitFor(() => {
      const found = document.querySelector<HTMLTextAreaElement>("textarea[data-chat-box]");
      expect(found).toBeTruthy();
      return found!;
    });
    await act(async () => void fireEvent.keyDown(box, { key: "k", code: "KeyK", ctrlKey: true }));
    const search = await screen.findByRole("dialog");
    expect(search.contains(document.activeElement)).toBe(true);
    await pressNew();
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(document.activeElement?.matches("textarea[data-chat-box]")).toBe(true));
  });

  it("closes the list of shortcuts with Ctrl+N, which stands in it", async () => {
    render(<App />);
    await screen.findByRole("radio", { name: "Code" });
    await act(async () => void fireEvent.keyDown(document.body, { key: "/", code: "Slash", ctrlKey: true }));
    await screen.findByRole("dialog");
    await pressNew();
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(document.activeElement?.matches("textarea[data-chat-box]")).toBe(true));
  });

  it("switches to Code, which asks for a folder when there is no project", async () => {
    render(<App />);

    const code = await screen.findByRole("radio", { name: "Code" });
    await act(async () => code.click());

    expect(code.getAttribute("aria-checked")).toBe("true");
    expect(screen.getByText("Open a project")).toBeTruthy();
    expect(screen.getByRole("button", { name: /open a folder/i })).toBeTruthy();
    expect(screen.getByRole("button", { name: /new project/i })).toBeTruthy();
    // Talk belongs to plain conversations, and never shows beside project work.
    expect(screen.queryByRole("button", { name: /talk/i })).toBeNull();
    expect(localStorage.getItem("draggy_mode")).toBe("code");
  });

  const chats = {
    id: "default",
    name: "",
    kind: "chat",
    rootPath: null,
    permissionMode: "auto",
    settings: {},
    grants: [],
    createdAt: 0,
    updatedAt: 0,
  };
  const weather = {
    ...chats,
    id: "weather",
    name: "weather-cli",
    kind: "project",
    rootPath: "C:\\projects\\weather-cli",
    permissionMode: "smart",
  };

  /** Opens the app on a project in Code. */
  async function openProject(api: FakeApi) {
    api.workspaces = [chats, weather];
    localStorage.setItem("draggy_mode", "code");
    localStorage.setItem("draggy_workspace", "weather");
    render(<App />);
    return screen.findByRole("button", { name: /permissions: smart/i }, FIRST_LOAD);
  }

  it("keeps running code and permissions out of the Chat composer", async () => {
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" });

    expect(screen.queryByRole("button", { name: /run code/i })).toBeNull();
    expect(screen.queryByRole("button", { name: /permissions: smart/i })).toBeNull();
  });

  it("gives the Code composer the project's permissions, with no switch for running code", async () => {
    const api = installFakeDraggyApi();
    const picker = await openProject(api);

    expect(picker).toBeTruthy();
    // Running code and commands are always on in Code; the permission mode governs them.
    expect(screen.queryByRole("button", { name: /run code/i })).toBeNull();

    await act(async () => picker.click());
    const plan = screen.getByRole("menuitemradio", { name: /plan only/i });
    await act(async () => plan.click());

    // Saved on the project, not on the app.
    expect(api.savedWorkspaces.at(-1)).toMatchObject({ id: "weather", permissionMode: "plan" });
  });

  it("writes a Code composer toggle to Code's settings and leaves Chat's alone", async () => {
    const api = installFakeDraggyApi();
    await openProject(api);

    await act(async () => fireEvent.keyDown(screen.getByRole("slider", { name: "Thinking effort" }), { key: "ArrowUp" }));

    const saved = JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? "{}");
    expect(saved.codeEffort).toBe("off");
    expect(saved.effort ?? "auto").toBe("auto");
  });

  it("has a level the model refused tried again once it is picked", async () => {
    const api = installFakeDraggyApi();
    const picked = vi.fn(async () => ({ success: true }));
    Object.assign(window.draggy!.providers!, { levelPicked: picked });
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "", codeModel: "@openai/gpt-5.5", language: "en" }));
    await openProject(api);

    await act(async () => fireEvent.keyDown(screen.getByRole("slider", { name: "Thinking effort" }), { key: "End" }));
    expect(picked.mock.calls).toEqual([["@openai/gpt-5.5", "max"]]);
  });

  it("comes back in the mode it was left in", async () => {
    localStorage.setItem("draggy_mode", "code");
    render(<App />);

    const code = await screen.findByRole("radio", { name: "Code" });
    expect(code.getAttribute("aria-checked")).toBe("true");

    await act(async () => screen.getByRole("radio", { name: "Chat" }).click());
    expect(screen.queryByText("Open a project")).toBeNull();
    expect(localStorage.getItem("draggy_mode")).toBe("chat");
  });
});

describe("the update indicator in the title bar", () => {
  let api: FakeApi;
  const indicator = () => screen.queryByRole("button", { name: "Update to latest version" });
  const available = (version: string) => ({ status: "available", version, percent: 0, notes: null });

  beforeEach(() => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    api = installFakeDraggyApi();
  });

  afterEach(() => {
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
    putOff(null);
    window.history.pushState(null, "", "/");
  });

  it("stays empty with no update, and for a local engine build alone", async () => {
    api.updaterState = { status: "current", version: null, percent: 0, notes: null };
    render(<App />);
    await screen.findAllByText("Appearance");
    expect(indicator()).toBeNull();
    await act(async () => api.updater.emit({ status: "current", version: null, percent: 0, notes: null, engine: "b11203" }));
    expect(indicator()).toBeNull();
  });

  it("shows an available update and lands on Updates in General", async () => {
    const scrolled: Element[] = [];
    Element.prototype.scrollIntoView = function () {
      scrolled.push(this);
    };
    api.updaterState = available("3.0.19");
    render(<App />);
    const button = await screen.findByRole("button", { name: "Update to latest version" });
    await act(async () => button.click());
    await waitFor(() => expect(document.activeElement?.getAttribute("data-setting")).toBe("Updates"));
    expect(scrolled).toContain(document.activeElement);
    expect(screen.getByRole("heading", { name: "General" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Install and restart" })).toBeTruthy();
  });

  it("lands there from the command palette, also with General already open and an update downloading", async () => {
    render(<App />);
    await screen.findAllByText("Appearance");
    await act(async () => api.updater.emit({ ...available("3.0.19"), status: "downloading", percent: 40 }));
    for (let round = 0; round < 2; round++) {
      fireEvent.keyDown(window, { key: "k", ctrlKey: true });
      fireEvent.change(await screen.findByRole("combobox", { name: translations.en.commandPalettePlaceholder }), { target: { value: `${translations.en.settings}: ${translations.en.settingsUpdates}` } });
      await act(async () => screen.getAllByRole("option")[0].click());
      await waitFor(() => expect(document.activeElement?.getAttribute("data-setting")).toBe("Updates"));
      expect(screen.getByText(/40%/)).toBeTruthy();
    }
  });

  it("hides after Later for that version, and comes back for a newer one", async () => {
    api.updaterState = available("3.0.19");
    render(<App />);
    const button = await screen.findByRole("button", { name: "Update to latest version" });
    await act(async () => button.click());
    await act(async () => screen.getByRole("button", { name: "Later" }).click());
    expect(indicator()).toBeNull();
    await act(async () => api.updater.emit(available("3.0.20")));
    expect(indicator()).toBeTruthy();
  });

  it("is not there during first-run setup", async () => {
    api.updaterState = available("3.0.19");
    window.history.pushState(null, "", "/?onboarding=true");
    render(<App />);
    await screen.findByRole("heading", { name: translations.en.onbWelcomeTitle });
    expect(indicator()).toBeNull();
  });
});

describe("an engine install a local model's start began", () => {
  let api: FakeApi;

  beforeEach(() => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    api = installFakeDraggyApi();
  });

  afterEach(() => {
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  it("shows in the download bar while the composer stays usable, and goes when it ends", async () => {
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" });
    expect(screen.queryByText("Setting up the AI engine")).toBeNull();

    await act(async () => api.ggufProgress.emit({ label: "AI Engine", phase: "downloading", percent: 40 }));
    expect(screen.getByText("Setting up the AI engine")).toBeTruthy();
    expect(screen.queryByText(/still downloading/i)).toBeNull();

    await act(async () => api.ggufProgress.emit({ label: "AI Engine", phase: "done", percent: 100 }));
    expect(screen.queryByText("Setting up the AI engine")).toBeNull();
  });

  it("leaves a model's own download to its screen", async () => {
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" });
    await act(async () => api.ggufProgress.emit({ label: "model.gguf", phase: "downloading", percent: 40 }));
    expect(screen.queryByText("Setting up the AI engine")).toBeNull();
  });
});

describe("a user who finished onboarding without Chrome for Testing", () => {
  let api: FakeApi;
  let install: ReturnType<typeof vi.fn>;
  const MISSING = {
    state: "missing",
    version: "159.0.8154.59",
    bytes: 208_943_154,
    diskBytes: 432_614_026,
    platform: "linux64",
    sha256: "90a5",
    folder: "/data/browser/chrome-for-testing",
  };

  beforeEach(() => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    api = installFakeDraggyApi();
    install = vi.fn(async () => ({ success: true }));
    const driver = (window as unknown as { draggy: { browserDriver: Record<string, unknown> } }).draggy.browserDriver;
    Object.assign(driver, { status: async () => MISSING, install });
  });

  afterEach(() => {
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  const browserBody = () => document.querySelector("[data-browser-body]");

  it("gets no popup, and finds Agent setup in the Browser pane once they open it", async () => {
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" });
    await act(async () => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(browserBody()).toBeNull();
    expect(screen.queryByText(translations.en.browserSetupTitle)).toBeNull();

    // The chat hydrates after the first paint, so the request repeats until there is a dock to open the pane in.
    for (let tries = 0; tries < 50 && !browserBody(); tries++) {
      await act(async () => {
        api.browserPaneOpen.emit();
        await new Promise((resolve) => setTimeout(resolve, 20));
      });
    }
    expect(screen.getByRole("tab", { name: translations.en.browserSetupTab }).getAttribute("aria-selected")).toBe("false");
    expect(screen.queryByText(translations.en.browserSetupTitle)).toBeNull();
    expect(install).not.toHaveBeenCalled();
  });

  it("tells the agent the browser is not set up", async () => {
    const turn = vi.mocked(runAgentTurn);
    turn.mockImplementationOnce(() => new Promise(() => {}));
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" });
    await act(async () => new Promise((resolve) => setTimeout(resolve, 50)));
    const composer = document.querySelector("form textarea") as HTMLTextAreaElement;
    fireEvent.change(composer, { target: { value: "Book me a table" } });
    await act(async () => fireEvent.submit(composer.closest("form") as HTMLFormElement));
    await vi.waitFor(() => expect(turn).toHaveBeenCalled());
    expect(turn.mock.calls[0][0].environment.browserAbsence).toBe("notSetUp");
  });

  it.each([
    ["default", true],
    ["some-project", false],
  ])("offers the documents of the workspace on screen: %s", async (workspaceId, offered) => {
    const { library } = (window as unknown as { draggy: { library: Record<string, unknown> } }).draggy;
    library.list = async () => ({ success: true, sources: [{ id: 1, path: "/docs", workspaceId, addedAt: 1, files: 1, chunks: 3 }] });
    const turn = vi.mocked(runAgentTurn);
    turn.mockClear();
    turn.mockImplementationOnce(() => new Promise(() => {}));
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" });
    await act(async () => new Promise((resolve) => setTimeout(resolve, 50)));
    const composer = document.querySelector("form textarea") as HTMLTextAreaElement;
    fireEvent.change(composer, { target: { value: "When is the contract due?" } });
    await act(async () => fireEvent.submit(composer.closest("form") as HTMLFormElement));
    await vi.waitFor(() => expect(turn).toHaveBeenCalled());
    expect(turn.mock.calls[0][0].environment.libraryReady).toBe(offered);
  });

  it("takes the browser tools away once a launch finds no sandbox, without a restart", async () => {
    const driver = (window as unknown as { draggy: { browserDriver: Record<string, unknown> } }).draggy.browserDriver;
    Object.assign(driver, { status: async () => ({ state: "ready", engine: "chrome-for-testing", version: "1" }) });
    const turn = vi.mocked(runAgentTurn);
    turn.mockImplementationOnce(() => new Promise(() => {}));
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" });
    await act(async () => new Promise((resolve) => setTimeout(resolve, 50)));
    act(() => api.browserDriverStatus.emit({ state: "unavailable", reason: "sandbox", cause: "appArmor", installed: true }));
    const composer = document.querySelector("form textarea") as HTMLTextAreaElement;
    fireEvent.change(composer, { target: { value: "Book me a table" } });
    await act(async () => fireEvent.submit(composer.closest("form") as HTMLFormElement));
    await vi.waitFor(() => expect(turn).toHaveBeenCalled());
    const environment = turn.mock.calls[0][0].environment;
    expect(environment.browserAvailable).toBe(false);
    expect(environment.browserAbsence).toBe("unavailable");
  });
});

/** The way from a sent message to the system notification, and from a click on it back to the chat. */
describe("the notification for an answer", () => {
  let api: FakeApi;
  const notifyDone = vi.fn(async (..._args: unknown[]) => ({ shown: true }));

  beforeEach(() => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    api = installFakeDraggyApi();
    Object.assign((window as unknown as { draggy: object }).draggy, { notifyDone });
    notifyDone.mockClear();
  });

  afterEach(() => {
    vi.restoreAllMocks();
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  it("names the chat, and a click on it opens that chat over whatever is on screen", async () => {
    let finish = (_result: Awaited<ReturnType<typeof runAgentTurn>>) => {};
    vi.mocked(runAgentTurn).mockImplementationOnce(() => new Promise((resolve) => (finish = resolve)));
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" });
    await act(async () => new Promise((resolve) => setTimeout(resolve, 50)));
    const composer = document.querySelector("form textarea") as HTMLTextAreaElement;
    fireEvent.change(composer, { target: { value: "Plan a week in Rome" } });
    await act(async () => fireEvent.submit(composer.closest("form") as HTMLFormElement));
    await screen.findAllByText("Plan a week in Rome");

    await act(async () => screen.getByRole("button", { name: "Settings" }).click());
    const overlay = (await screen.findAllByText("Appearance"))[0].closest("[aria-hidden]");
    expect(overlay?.getAttribute("aria-hidden")).toBe("false");

    const later = Date.now() + 60_000;
    vi.spyOn(Date, "now").mockImplementation(() => later);
    await act(async () =>
      finish({ steps: [], content: "Day one", textContent: "Day one", exhausted: false, outOfContext: false, aborted: false } as unknown as Awaited<ReturnType<typeof runAgentTurn>>),
    );
    await waitFor(() => expect(notifyDone).toHaveBeenCalledTimes(1));
    const [title, body, chatId] = notifyDone.mock.calls[0];
    expect([title, body]).toEqual(["Plan a week in Rome", translations.en.noticeReady]);

    act(() => api.notifyOpen.emit(chatId as string));
    expect(overlay?.getAttribute("aria-hidden")).toBe("true");
  });

  it("can be switched off in General", async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
    const toggle = await screen.findByRole("switch", { name: translations.en.answerNotices });
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    await waitFor(() => expect(JSON.parse(localStorage.getItem(SETTINGS_KEY)!).answerNotices).toBe(false));
  });
});

/** Closing the Browser pane, by any route, tells main so it can quit the agent's browser. */
describe("closing the Browser pane", () => {
  let api: FakeApi;

  beforeEach(() => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    api = installFakeDraggyApi();
  });

  afterEach(() => {
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  async function openBrowser() {
    render(<App />);
    // The open event lands once the chats have loaded, as it does when main asks after start-up.
    return waitFor(async () => {
      await act(async () => api.browserPaneOpen.emit());
      return screen.getByRole("button", { name: "Close pane Browser" });
    }, FIRST_LOAD);
  }

  const closes = () => api.paneCalls.filter((call) => call === "closed").length;

  it("tells main once when its X is clicked", async () => {
    const close = await openBrowser();
    expect(closes()).toBe(0);
    await act(async () => close.click());
    expect(screen.queryByRole("tab", { name: /Browser/ })).toBeNull();
    expect(closes()).toBe(1);
  });

  it("tells main once when the close shortcut takes it away", async () => {
    await openBrowser();
    await act(async () => {
      fireEvent.keyDown(window, { key: "\\", ctrlKey: true });
    });
    expect(screen.queryByRole("tab", { name: /Browser/ })).toBeNull();
    expect(closes()).toBe(1);
  });

  it("says nothing while the pane stays in the dock", async () => {
    await openBrowser();
    const dock = document.querySelector<HTMLElement>("[data-region=dock]")!;
    await act(async () => within(dock).getByRole("button", { name: "Maximize" }).click());
    await act(async () => api.browserPaneOpen.emit());
    expect(screen.getByRole("tab", { name: /Browser/ })).toBeTruthy();
    expect(closes()).toBe(0);
  });
});

describe("a request for the Browser pane", () => {
  afterEach(() => {
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  it("opens it in the chat that was drawn a moment ago", async () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    const api = installFakeDraggyApi();
    const chat = {
      id: "trips", title: "Trips", updatedAt: 1,
      messages: [{ id: "u", role: "user", content: "Do fewer people cycle in the rain?" }],
    };
    Object.assign(window.draggy!.db!, { loadChats: async () => ({ success: true, chats: [chat] }) });
    // Right after the chat is drawn, before React runs the effects that wait for the next free moment.
    const drawn = new MutationObserver(() => {
      if (!document.body.textContent?.includes(chat.messages[0].content)) return;
      drawn.disconnect();
      api.browserPaneOpen.emit();
    });
    drawn.observe(document.body, { childList: true, subtree: true });
    render(<App />);
    expect(await screen.findByRole("tab", { name: /Browser/ }, FIRST_LOAD)).toBeTruthy();
  });
});

/** The runtime is picked once, in AppShell, from the hidden setting: a wrong test there would ship "core" to everyone. */
describe("the agent runtime the window loads with", () => {
  let api: FakeApi;

  afterEach(() => {
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
    vi.mocked(runAgentTurn).mockClear();
  });

  async function sendFromTheComposer(settings: Record<string, unknown>) {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en", ...settings }));
    api = installFakeDraggyApi();
    vi.mocked(runAgentTurn).mockImplementation(() => new Promise(() => {}));
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" });
    await act(async () => new Promise((resolve) => setTimeout(resolve, 50)));
    const composer = document.querySelector("form textarea") as HTMLTextAreaElement;
    fireEvent.change(composer, { target: { value: "Hello there" } });
    await act(async () => fireEvent.submit(composer.closest("form") as HTMLFormElement));
  }

  const coreCalls = () => api.agentCalls.filter((call) => call.channel === "task" || call.channel === "hostReply");

  it("sends through the web manager by default, and no core channel is called", async () => {
    await sendFromTheComposer({});
    await vi.waitFor(() => expect(runAgentTurn).toHaveBeenCalled());
    expect(coreCalls()).toEqual([]);
  });

  it("sends through Rust's task manager on core, and the web loop never runs", async () => {
    await sendFromTheComposer({ agentRuntime: "core" });
    await vi.waitFor(() => expect(api.agentCalls.some((call) => call.channel === "task" && call.payload.type === "send")).toBe(true));
    expect(api.agentCalls.find((call) => call.payload.type === "send")?.payload).toMatchObject({ content: "Hello there" });
    expect(runAgentTurn).not.toHaveBeenCalled();
  });
});

describe("a chat with an attachment that cannot be read", () => {
  const reason = 'The attachment "photo.png" could not be read: Permission denied (os error 13)';
  const messages = (picture: string) => [
    { id: "m1", role: "user", content: "What is on this photo?", attachments: [{ name: "photo.png", type: "image/png", content: picture }] },
    { id: "m2", role: "assistant", content: "A lighthouse at dusk." },
  ];
  const stored = { id: "c1", title: "Lighthouse", updatedAt: 1, isGenerating: false };
  let readable = false;
  const saves = vi.fn(async (_save: { chat?: { id: string }; id?: string }) => ({ success: true }));
  // A chat of an earlier test can still be saved late on a slow machine.
  const savesOfThisChat = () => saves.mock.calls.filter(([save]) => (save.chat ?? save).id === stored.id);

  beforeEach(() => {
    readable = false;
    saves.mockClear();
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
  });

  afterEach(() => {
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  it("can be read, says which one and why, and goes on once it reads", async () => {
    const api = installFakeDraggyApi();
    Object.assign((window as unknown as { draggy: { db: object } }).draggy.db, {
      loadChats: async () => ({ success: true, chats: [{ ...stored, messages: null, messageCount: 2 }] }),
      loadChat: async (_id: string, preview: boolean) =>
        preview || readable
          ? { success: true, chat: { ...stored, messages: messages(readable ? "data:image/png;base64,iVBORw0K" : "") }, attachmentsLeftOut: !readable }
          : { success: false, error: reason },
      saveChat: saves,
      saveMessages: saves,
    });
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" }, FIRST_LOAD);
    act(() => api.notifyOpen.emit("c1"));

    const line = (await screen.findByText(new RegExp("photo.png.*Permission denied"), undefined, FIRST_LOAD)).closest('[role="status"]') as HTMLElement;
    expect(screen.getByText("A lighthouse at dusk.")).toBeTruthy();
    expect(screen.getByText("What is on this photo?")).toBeTruthy();

    // What is typed stays in the field and nothing is sent or saved.
    const composer = document.querySelector("form textarea") as HTMLTextAreaElement;
    fireEvent.change(composer, { target: { value: "And where is it?" } });
    await act(async () => void fireEvent.submit(composer.closest("form") as HTMLFormElement));
    expect(composer.value).toBe("And where is it?");
    const send = () => screen.getByRole("button", { name: translations.en.send }) as HTMLButtonElement;
    expect([send().disabled, send().title]).toEqual([true, translations.en.composerChatUnread]);
    expect(savesOfThisChat()).toEqual([]);

    readable = true;
    await act(async () => within(line).getByRole("button", { name: translations.en.retry }).click());
    await waitFor(() => expect(screen.queryByText(new RegExp("Permission denied"))).toBeNull(), FIRST_LOAD);
    expect(screen.getByText("A lighthouse at dusk.")).toBeTruthy();
    expect(send().disabled).toBe(false);
    expect(composer.value).toBe("And where is it?");
  });

  it("gives back a message sent before that was known, with its files", async () => {
    const api = installFakeDraggyApi();
    let fail = () => {};
    const read = new Promise<void>((resolve) => (fail = resolve));
    Object.assign((window as unknown as { draggy: { db: object } }).draggy.db, {
      loadChats: async () => ({ success: true, chats: [{ ...stored, messages: null, messageCount: 2 }] }),
      loadChat: async (_id: string, preview: boolean) => {
        if (preview) return { success: true, chat: { ...stored, messages: messages("") }, attachmentsLeftOut: true };
        await read;
        return { success: false, error: reason };
      },
    });
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" }, FIRST_LOAD);
    act(() => api.notifyOpen.emit("c1"));
    await screen.findByText("A lighthouse at dusk.", undefined, FIRST_LOAD);

    const composer = () => document.querySelector("form textarea") as HTMLTextAreaElement;
    const picker = document.querySelector('form input[type="file"]') as HTMLInputElement;
    fireEvent.change(picker, { target: { files: [new File(["52.1 N"], "place.txt", { type: "text/plain" })] } });
    await screen.findByText("place.txt");
    fireEvent.change(composer(), { target: { value: "And where is it?" } });
    await act(async () => void fireEvent.submit(composer().closest("form") as HTMLFormElement));
    expect(composer().value).toBe("");
    expect(screen.queryByText("place.txt")).toBeNull();
    fireEvent.change(composer(), { target: { value: "Thanks" } });

    await act(async () => fail());
    await waitFor(() => expect(composer().value).toBe("And where is it?\nThanks"), FIRST_LOAD);
    expect(screen.getByText("place.txt")).toBeTruthy();
  });
});

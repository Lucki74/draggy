// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import BrowserPane from "../browser/BrowserPane";
import { registerOverlay } from "../ui/overlays";
import { translations } from "../translations";
import { GLYPHS } from "../ui/icons/glyphs.generated";

/** The Browser pane only reports where its body is and whether the native page should show. */

const t = (key: string) => translations.en[key] || key;

let pushState: (state: Record<string, unknown>) => void = () => {};
let pushAgent: (state: Record<string, unknown>) => void = () => {};
let pushTabs: (tabs: Record<string, unknown>[]) => void = () => {};
let calls: unknown[] = [];
let tabCalls: unknown[][] = [];
const sendInput = vi.fn(async () => ({ success: true }));
const stop = vi.fn(async () => ({ success: true }));

const AGENT = {
  active: true,
  step: "reading",
  mode: "active",
  stepCount: 1,
  url: "https://github.com/Lucki74/draggy/issues",
  title: "Issues",
  isolated: true,
  visionCaptioner: false,
  previewDataUrl: "data:image/jpeg;base64,AAAA",
};

const USER_TABS = [
  { index: 0, title: "SQLite", url: "https://en.wikipedia.org/wiki/SQLite", active: true },
  { index: 1, title: "", url: "https://v2.tauri.app/", active: false },
];

const PAGE = {
  url: "https://example.com/",
  title: "Example",
  canGoBack: false,
  canGoForward: false,
  loading: false,
  adblock: true,
};

/** What main sends for a tab with no page, from `bar_state` in `ipc/browser.rs`. */
const EMPTY_STATE = { url: "", title: "", loading: false, error: null, canGoBack: false, canGoForward: false, adblock: true };

beforeEach(() => {
  calls = [];
  tabCalls = [];
  sendInput.mockClear();
  stop.mockClear();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  vi.stubGlobal("requestAnimationFrame", (run: () => void) => {
    run();
    return 0;
  });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(800, 80, 400, 600));
  (window as unknown as { draggy: unknown }).draggy = {
    browserBar: {
      action: vi.fn(async () => ({ success: true })),
      setMenuOpen: vi.fn(async () => ({ success: true })),
      setAdblock: vi.fn(async () => ({ success: true })),
      onState: (callback: (state: Record<string, unknown>) => void) => {
        pushState = callback;
        return () => {};
      },
    },
    browserPane: {
      setBounds: async (rect: unknown) => {
        calls.push(rect);
        return { success: true };
      },
      setVisible: async (visible: boolean) => {
        calls.push(visible);
        return { success: true };
      },
      onOpen: () => () => {},
      tabs: async (...args: unknown[]) => {
        tabCalls.push(args);
        return { success: true, tabs: USER_TABS };
      },
      onTabs: (callback: typeof pushTabs) => {
        pushTabs = callback;
        return () => {};
      },
    },
    browserAgent: {
      stop,
      pause: vi.fn(async () => ({ success: true })),
      resume: vi.fn(async () => ({ success: true })),
      takeOver: vi.fn(async () => ({ success: true })),
      sendInput,
      onState: (callback: typeof pushAgent) => {
        pushAgent = callback;
        return () => {};
      },
    },
  };
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

/** Screens whose media queries see their nominal scale, while the page reads it widened from single precision, as
 * WebKit and WebView2 report 1.1 as 1.100000023841858. Moving fires `change` on the queries whose answer flips. */
function fakeScreens(start: number) {
  let scale = start;
  const lists: { query: string; matched: boolean; listeners: (() => void)[] }[] = [];
  const number = (query: string, feature: string) => {
    const found = new RegExp(`\\(${feature}:\\s*([\\d.]+)dppx\\)`).exec(query);
    return found ? Number(found[1]) : null;
  };
  const matches = (query: string) => {
    const exact = number(query, "resolution");
    const low = number(query, "min-resolution") ?? -Infinity;
    const high = number(query, "max-resolution") ?? Infinity;
    return exact === null ? low <= scale && scale <= high : exact === scale;
  };
  const show = (next: number) => {
    scale = next;
    vi.stubGlobal("devicePixelRatio", Math.fround(next));
  };
  show(start);
  vi.stubGlobal("matchMedia", (query: string) => {
    const list = { query, matched: matches(query), listeners: [] as (() => void)[] };
    lists.push(list);
    return {
      media: query,
      get matches() {
        return matches(query);
      },
      addEventListener: (_type: string, listener: () => void) => list.listeners.push(listener),
      removeEventListener: (_type: string, listener: () => void) => {
        list.listeners = list.listeners.filter((one) => one !== listener);
      },
    };
  });
  return {
    move(next: number) {
      show(next);
      for (const list of [...lists]) {
        const now = matches(list.query);
        if (now === list.matched) continue;
        list.matched = now;
        // Every listener here was added with `once`.
        const fire = list.listeners;
        list.listeners = [];
        fire.forEach((listener) => listener());
      }
    },
  };
}

describe("BrowserPane", () => {
  it("keeps the page hidden and explains itself before anything is open", () => {
    render(<BrowserPane t={t} />);
    expect(screen.getByText(t("browserEmpty"))).toBeTruthy();
    expect(calls).toContainEqual({ x: 800, y: 80, width: 400, height: 600 });
    expect(calls.at(-1)).toBe(false);
  });

  it("places the page in screen pixels, so zoom and display scaling keep it on the pane", () => {
    vi.stubGlobal("devicePixelRatio", 1.5);
    render(<BrowserPane t={t} />);
    expect(calls).toContainEqual({ x: 1200, y: 120, width: 600, height: 900 });
  });

  it("places the page again when the window moves to a screen with another scale", () => {
    const screens = fakeScreens(1.1);
    render(<BrowserPane t={t} />);
    act(() => screens.move(1.5));
    expect(calls.at(-1)).toEqual({ x: 1200, y: 120, width: 600, height: 900 });
    act(() => screens.move(2));
    expect(calls.at(-1)).toEqual({ x: 1600, y: 160, width: 800, height: 1200 });
  });

  it("shows the page once one has loaded, and hides it again on unmount", () => {
    const { unmount } = render(<BrowserPane t={t} />);
    act(() => pushState(PAGE));
    expect(screen.queryByText(t("browserEmpty"))).toBeNull();
    expect(calls.at(-1)).toBe(true);

    unmount();
    expect(calls.at(-1)).toBe(false);
  });

  it("steps aside while a menu or dialog overlaps it", () => {
    render(<BrowserPane t={t} />);
    act(() => pushState(PAGE));
    expect(calls.at(-1)).toBe(true);

    let close = () => {};
    act(() => {
      close = registerOverlay(() => new DOMRect(900, 100, 200, 200));
    });
    expect(calls.at(-1)).toBe(false);

    act(() => close());
    expect(calls.at(-1)).toBe(true);
  });

  it("retries a failed page through the bar's navigate action", async () => {
    const browserNavigate = vi.fn();
    const draggy = (window as unknown as { draggy: { browserBar: { action: ReturnType<typeof vi.fn> } } }).draggy;
    Object.assign(draggy, { browserNavigate });
    render(<BrowserPane t={t} />);
    act(() => pushState({ ...PAGE, error: "net::ERR_NAME_NOT_RESOLVED" }));

    await act(async () => screen.getByRole("button", { name: t("browserRetry") }).click());
    expect(draggy.browserBar.action).toHaveBeenCalledWith("navigate", PAGE.url);
    expect(browserNavigate).not.toHaveBeenCalled();
  });

  it("shows the padlock only beside a page that is there", () => {
    const { container } = render(<BrowserPane t={t} />);
    act(() => pushState({ ...PAGE, url: "https://nowhere.example/" }));
    expect(container.querySelector("form svg.text-ok")).not.toBeNull();
    act(() => pushState({ ...PAGE, url: "https://nowhere.example/", error: "certificate" }));
    expect(container.querySelector("form svg.text-ok")).toBeNull();
  });

  it("keeps the address of a page that failed and says in one sentence what happened", () => {
    render(<BrowserPane t={t} />);
    const said = (error: string, url = "https://nowhere.example/a?b=1") => {
      act(() => pushState({ ...PAGE, url, error }));
      return within(screen.getByRole("alert")).getByText(/\w/, { selector: "p" }).textContent;
    };
    expect(said("notFound")).toBe("No website was found at nowhere.example. Check the address.");
    expect(screen.queryByDisplayValue("https://nowhere.example/a?b=1")).not.toBeNull();
    expect(said("refused", "http://localhost:81/")).toBe("Nothing answers at localhost:81. The server may be switched off.");
    expect(said("certificate")).toContain("The certificate of nowhere.example can't be trusted");
    expect(said("timedOut")).toBe("nowhere.example took too long to answer.");
    expect(said("failed")).toBe(t("browserLoadFailed"));
    expect(said("timedOut", "http://sam:secret@router.local:8080/")).toBe("router.local:8080 took too long to answer.");

    vi.spyOn(navigator, "onLine", "get").mockReturnValue(false);
    expect(said("notFound")).toBe(t("browserOffline"));
    expect(said("refused", "http://localhost:81/")).toContain("Nothing answers at localhost:81");
    expect(said("failed", "http://localhost:25/")).toBe(t("browserLoadFailed"));
  });

  it("stays put for a layer somewhere else in the window", () => {
    render(<BrowserPane t={t} />);
    act(() => pushState(PAGE));
    const before = calls.length;

    let close = () => {};
    act(() => {
      close = registerOverlay(() => new DOMRect(10, 10, 200, 200));
    });
    expect(calls.length).toBe(before);
    act(() => close());
  });

  it("lists the user's tabs and switches between them through main", async () => {
    render(<BrowserPane t={t} />);
    await act(async () => {});
    expect(screen.getByRole("tab", { name: /SQLite/ }).getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("tab", { name: /v2\.tauri\.app/ })).toBeTruthy();
    fireEvent.click(screen.getByRole("tab", { name: /v2\.tauri\.app/ }));
    expect(tabCalls).toContainEqual(["select", { index: 1 }]);
    fireEvent.click(screen.getByRole("button", { name: `${t("browserCloseTab")} SQLite` }));
    expect(tabCalls).toContainEqual(["close", { index: 0 }]);
    fireEvent.click(screen.getByRole("button", { name: t("browserNewTab") }));
    expect(tabCalls).toContainEqual(["new"]);
  });

  it("closes the last tab too, leaving an empty tab in its place", async () => {
    render(<BrowserPane t={t} />);
    await act(async () => {});
    act(() => pushTabs([USER_TABS[0]]));
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: `${t("browserCloseTab")} SQLite` }));
    });
    expect(tabCalls.slice(1)).toEqual([["new"], ["close", { index: 0 }]]);
  });

  it("leaves the address bar empty after the last tab closes, with nothing to go back, forward or reload to", async () => {
    const page = { index: 0, title: "SQLite", url: "https://en.wikipedia.org/wiki/SQLite", active: true };
    const empty = { index: 1, title: "", url: "", active: true };
    // As main's pane_tab answers each action: the front tab's bar state, then the tab list, then the reply.
    const pane = (window as unknown as { draggy: { browserPane: { tabs: unknown } } }).draggy.browserPane;
    pane.tabs = async (action: string) => {
      if (action === "new") {
        pushState({ ...EMPTY_STATE });
        pushTabs([{ ...page, active: false }, empty]);
      }
      if (action === "close") {
        pushState({ ...EMPTY_STATE });
        pushTabs([{ ...empty, index: 0 }]);
      }
      return { success: true, tabs: [page] };
    };
    render(<BrowserPane t={t} />);
    await act(async () => {});
    act(() => pushState({ ...PAGE, url: page.url, canGoBack: true }));
    const address = screen.getByRole("textbox", { name: t("browserAddress") }) as HTMLInputElement;
    expect(address.value).toBe(page.url);
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: `${t("browserCloseTab")} SQLite` }));
    });
    expect(address.value).toBe("");
    expect(address.placeholder).toBe(t("browserAddress"));
    expect(screen.getByText(t("browserEmpty"))).toBeTruthy();
    for (const name of ["browserBack", "browserForward", "browserReload"]) {
      expect((screen.getByRole("button", { name: t(name) }) as HTMLButtonElement).disabled).toBe(true);
    }
  });

  it("keeps a typed address in the bar from Enter until the page reports back", async () => {
    render(<BrowserPane t={t} />);
    await act(async () => {});
    act(() => pushState({ ...EMPTY_STATE }));
    const address = screen.getByRole("textbox", { name: t("browserAddress") }) as HTMLInputElement;
    act(() => address.focus());
    fireEvent.change(address, { target: { value: "example.com" } });
    // Main answers only after the load has started, so nothing arrives between Enter and that answer.
    fireEvent.submit(address.closest("form") as HTMLFormElement);
    expect(window.draggy?.browserBar.action).toHaveBeenCalledWith("navigate", "example.com");
    expect(address.value).toBe("example.com");
    act(() => pushState({ ...PAGE, loading: true }));
    expect(address.value).toBe(PAGE.url);
  });

  it("brings the agent's tab forward as it starts, drawing its picture instead of the native page", async () => {
    render(<BrowserPane t={t} />);
    act(() => pushState(PAGE));
    expect(calls.at(-1)).toBe(true);
    await act(async () => pushAgent(AGENT));
    const agentTab = screen.getByRole("tab", { name: /Agent · Issues/ });
    expect(agentTab.getAttribute("aria-selected")).toBe("true");
    expect(calls.at(-1)).toBe(false);
    expect(screen.getByRole("img", { name: t("browserAgentViewport") }).querySelector("img")?.getAttribute("src")).toBe(AGENT.previewDataUrl);
    expect(screen.getByRole("status").textContent).toContain(t("browserAgentReading"));
    expect(screen.getByText(t("browserVisionOff"))).toBeTruthy();
    expect(tabCalls.some(([action]) => action === "select-agent")).toBe(false);
  });

  it("lets the user go back to their own tab while the agent works, and returns when it stops", async () => {
    render(<BrowserPane t={t} />);
    act(() => pushState(PAGE));
    await act(async () => pushAgent(AGENT));
    fireEvent.click(screen.getByRole("tab", { name: /SQLite/ }));
    expect(calls.at(-1)).toBe(true);
    expect(screen.queryByRole("img", { name: t("browserAgentViewport") })).toBeNull();
    act(() => pushAgent({ ...AGENT, stepCount: 2 }));
    expect(calls.at(-1)).toBe(true);
    act(() => pushAgent({ ...AGENT, mode: "needs_user", handoff: { kind: "captcha", host: "github.com" } }));
    expect(screen.getByText(t("browserNeedsYou"))).toBeTruthy();
    act(() => pushAgent({ active: false, step: null, mode: "idle" }));
    expect(screen.queryByRole("tab", { name: /Agent ·/ })).toBeNull();
    expect(calls.at(-1)).toBe(true);
  });

  it("relays the user's clicks and keys to the agent's page only once they take over", async () => {
    render(<BrowserPane t={t} />);
    await act(async () => pushAgent(AGENT));
    const viewport = screen.getByRole("img", { name: t("browserAgentViewport") });
    const picture = viewport.querySelector("img") as HTMLImageElement;
    fireEvent.click(picture, { clientX: 1000, clientY: 380 });
    expect(sendInput).not.toHaveBeenCalled();

    act(() => pushAgent({ ...AGENT, mode: "takeover" }));
    const interactive = screen.getByRole("application", { name: t("browserAgentViewport") });
    fireEvent.click(picture, { clientX: 1000, clientY: 380 });
    fireEvent.keyDown(interactive, { key: "a" });
    fireEvent.keyDown(interactive, { key: "Enter" });
    fireEvent.keyDown(interactive, { key: "Tab" });
    await act(async () => {});
    expect(sendInput.mock.calls).toEqual([
      [{ kind: "click", x: 0.5, y: 0.5 }],
      [{ kind: "type", text: "a" }],
      [{ kind: "key", key: "Enter" }],
    ]);
  });

  /** What an input method does with the field that has the focus: it writes, and at the end it says so. */
  const compose = (field: HTMLTextAreaElement, steps: string[]) => {
    fireEvent.compositionStart(field);
    for (const step of steps) {
      fireEvent.keyDown(field, { key: "Process", keyCode: 229 });
      fireEvent.input(field, { target: { value: step }, isComposing: true });
    }
    fireEvent.keyDown(field, { key: "Enter", keyCode: 229 });
    fireEvent.compositionEnd(field);
  };
  const takeOver = async () => {
    render(<BrowserPane t={t} />);
    await act(async () => pushAgent({ ...AGENT, mode: "takeover" }));
    const viewport = screen.getByRole("application", { name: t("browserAgentViewport") });
    fireEvent.click(viewport.querySelector("img") as HTMLImageElement, { clientX: 1000, clientY: 380 });
    await act(async () => {});
    sendInput.mockClear();
    return document.activeElement as HTMLTextAreaElement;
  };

  it("relays accents and other scripts whole, once the input method is done with them", async () => {
    const field = await takeOver();
    fireEvent.keyDown(field, { key: "Dead" });
    compose(field, ["´", "é"]);
    compose(field, ["n", "に", "にほ", "日本"]);
    fireEvent.keyDown(field, { key: "Enter" });
    // An emoji picker or dictation writes without composing.
    fireEvent.input(field, { target: { value: "🙂" } });
    await act(async () => {});
    expect(sendInput.mock.calls).toEqual([
      [{ kind: "type", text: "é" }],
      [{ kind: "type", text: "日本" }],
      [{ kind: "key", key: "Enter" }],
      [{ kind: "type", text: "🙂" }],
    ]);
  });

  it("relays nothing when the input method is cancelled", async () => {
    const field = await takeOver();
    compose(field, ["に", ""]);
    await act(async () => {});
    expect(sendInput).not.toHaveBeenCalled();
  });

  it.each([
    ["Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)", { kind: "type", text: "@" }],
    ["Mozilla/5.0 (X11; Linux x86_64)", { kind: "key", key: "Alt+@" }],
  ])("reads Option as part of the character on a Mac only (%s)", async (agent, input) => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue(agent);
    fireEvent.keyDown(await takeOver(), { key: "@", altKey: true });
    await act(async () => {});
    expect(sendInput.mock.calls).toEqual([[input]]);
  });

  it("stops the agent on Esc from its page without reaching the dock", async () => {
    const dock = vi.fn();
    window.addEventListener("keydown", dock);
    render(<BrowserPane t={t} />);
    await act(async () => pushAgent(AGENT));
    fireEvent.keyDown(screen.getByRole("img", { name: t("browserAgentViewport") }), { key: "Escape" });
    expect(stop).toHaveBeenCalledTimes(1);
    expect(dock).not.toHaveBeenCalled();
    window.removeEventListener("keydown", dock);
  });

  it("on Windows switches the native view to the agent's own tab and keeps it shown", async () => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
    render(<BrowserPane t={t} />);
    await act(async () => {});
    act(() => pushState(PAGE));
    await act(async () => pushAgent(AGENT));
    expect(tabCalls).toContainEqual(["select-agent"]);
    expect(calls.at(-1)).toBe(true);
    expect(screen.queryByRole("img", { name: t("browserAgentViewport") })).toBeNull();
    await act(async () => fireEvent.click(screen.getByRole("tab", { name: /SQLite/ })));
    expect(tabCalls.at(-1)).toEqual(["select", { index: 0 }]);
    await act(async () => pushAgent({ ...AGENT, stepCount: 2 }));
    expect(tabCalls.at(-1)).toEqual(["select-agent"]);
  });
});

describe("the Agent setup tab", () => {
  const MISSING = {
    state: "missing",
    version: "131.0.6778.85",
    bytes: 160_000_000,
    diskBytes: 400_000_000,
    platform: "mac-arm64",
    sha256: "ab",
    folder: "/data/browser/chrome-for-testing",
  };
  const READY = { state: "ready", engine: "chrome-for-testing", version: "131.0.6778.85" };
  let driverStatus: Record<string, unknown>;
  let finishInstall: (result: { success: boolean; error?: string }) => void;
  let sendProgress: ((progress: Record<string, unknown>) => void) | null;
  let driver: Record<string, ReturnType<typeof vi.fn>>;

  beforeEach(() => {
    driverStatus = MISSING;
    sendProgress = null;
    driver = {
      status: vi.fn(async () => driverStatus),
      install: vi.fn(
        () =>
          new Promise((resolve) => {
            finishInstall = resolve;
          }),
      ),
      cancel: vi.fn(async () => ({ success: true })),
      remove: vi.fn(async () => ({ success: true })),
      onProgress: vi.fn((callback: typeof sendProgress) => {
        sendProgress = callback;
        return () => {
          sendProgress = null;
        };
      }),
      onStatus: vi.fn(() => () => {}),
    };
    Object.assign((window as unknown as { draggy: object }).draggy, { browserDriver: driver });
  });

  /** A fresh driver store and pane, so no test inherits another's install. */
  async function renderPane() {
    vi.resetModules();
    const { default: Pane } = await import("../browser/BrowserPane");
    render(<Pane t={t} />);
    await act(async () => {});
    act(() => pushState(PAGE));
  }

  const setupTab = () => screen.queryByRole("tab", { name: t("browserSetupTab") });
  const enable = () => screen.getByRole("button", { name: t("browserSetupEnable").replace("{size}", "160") });

  async function openSetup() {
    await act(async () => fireEvent.click(setupTab() as HTMLElement));
  }

  async function startInstall() {
    await openSetup();
    await act(async () => fireEvent.click(enable()));
  }

  it("offers the setup on macOS and Linux without taking the user's tab", async () => {
    await renderPane();
    expect(setupTab()?.getAttribute("aria-selected")).toBe("false");
    expect(screen.getByRole("tab", { name: /SQLite/ }).getAttribute("aria-selected")).toBe("true");
    expect(screen.queryByText(t("browserSetupTitle"))).toBeNull();
    expect(calls.at(-1)).toBe(true);
    expect(driver.install).not.toHaveBeenCalled();
    // Page titles are capped in width; the setup tab's fixed label is not, so French fits.
    expect(screen.getByRole("tab", { name: /SQLite/ }).className).toContain("max-w-44");
    expect(setupTab()?.className).not.toContain("max-w-");
  });

  it("hides the native page behind the card, and brings it back on the user's tab", async () => {
    await renderPane();
    await openSetup();
    expect(setupTab()?.getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("tab", { name: /SQLite/ }).getAttribute("aria-selected")).toBe("false");
    expect(calls.at(-1)).toBe(false);
    expect(screen.getByText(t("browserSetupAddress"))).toBeTruthy();
    expect(setupTab()?.querySelector("path")?.getAttribute("d")).toBe(GLYPHS["download-simple"].regular[0]);
    expect(screen.getByText(/It's a 160 MB download and takes about 400 MB on disk/)).toBeTruthy();
    const details = screen.getByText(t("browserSetupMore")).closest("details");
    expect(details?.open).toBe(false);
    expect(details?.textContent).toContain(t("browserSetupStorageDetail"));
    expect(driver.install).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("tab", { name: /SQLite/ }));
    expect(calls.at(-1)).toBe(true);
    expect(screen.queryByText(t("browserSetupTitle"))).toBeNull();
  });

  it("shows the install's progress, cancels it, and offers the download again", async () => {
    await renderPane();
    await startInstall();
    expect(driver.install).toHaveBeenCalledTimes(1);
    act(() => sendProgress?.({ phase: "download", received: 40, total: 100 }));
    expect(screen.getByText(t("agentBrowserDownloading").replace("{percent}", "40"))).toBeTruthy();
    expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("40");
    expect(setupTab()?.querySelector(".animate-spin")).toBeTruthy();

    await act(async () => fireEvent.click(screen.getByRole("button", { name: t("cancel") })));
    expect(driver.cancel).toHaveBeenCalled();
    await act(async () => finishInstall({ success: false, error: "cancelled" }));
    expect(screen.queryByRole("progressbar")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(enable()).toBeTruthy();
  });

  it("leaves for the user's tab once Chrome is installed", async () => {
    await renderPane();
    await startInstall();
    expect(calls.at(-1)).toBe(false);
    driverStatus = READY;
    await act(async () => finishInstall({ success: true }));
    expect(setupTab()).toBeNull();
    expect(screen.queryByText(t("browserSetupTitle"))).toBeNull();
    expect(screen.getByRole("tab", { name: /SQLite/ }).getAttribute("aria-selected")).toBe("true");
    expect(calls.at(-1)).toBe(true);
  });

  it("says why an install failed and retries it", async () => {
    await renderPane();
    await startInstall();
    await act(async () => finishInstall({ success: false, error: "offline" }));
    expect(screen.getByRole("alert").textContent).toBe(t("agentBrowserOffline"));
    await act(async () => fireEvent.click(screen.getByRole("button", { name: t("browserRetry") })));
    expect(driver.install).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("keeps the tab after Not now, and opening it shows the card again", async () => {
    await renderPane();
    await openSetup();
    fireEvent.click(screen.getByRole("button", { name: t("browserSetupNotNow") }));
    expect(screen.queryByText(t("browserSetupTitle"))).toBeNull();
    expect(setupTab()?.getAttribute("aria-selected")).toBe("false");
    expect(calls.at(-1)).toBe(true);

    await openSetup();
    expect(screen.getByText(t("browserSetupTitle"))).toBeTruthy();
    expect(driver.install).not.toHaveBeenCalled();
  });

  it("leaves the setup tab for the agent's when the agent starts browsing", async () => {
    await renderPane();
    await openSetup();
    await act(async () => pushAgent(AGENT));
    expect(setupTab()).toBeNull();
    expect(screen.queryByText(t("browserSetupTitle"))).toBeNull();
    expect(screen.getByRole("tab", { name: /Issues/ }).getAttribute("aria-selected")).toBe("true");
  });

  it("leaves the setup tab when the user opens a new tab", async () => {
    await renderPane();
    await openSetup();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: t("browserNewTab") })));
    expect(tabCalls.at(-1)).toEqual(["new"]);
    expect(setupTab()?.getAttribute("aria-selected")).toBe("false");
    expect(screen.queryByText(t("browserSetupTitle"))).toBeNull();
    expect(calls.at(-1)).toBe(true);
  });

  it("states the size while an install from Settings is running", async () => {
    driverStatus = { ...MISSING, state: "installing" };
    await renderPane();
    await openSetup();
    expect(screen.getByText(/It's a 160 MB download and takes about 400 MB on disk/)).toBeTruthy();
    expect(screen.getByRole("button", { name: t("cancel") })).toBeTruthy();
  });

  it("never offers it on Windows, which drives WebView2", async () => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
    await renderPane();
    expect(setupTab()).toBeNull();
    expect(screen.queryByText(t("browserSetupTitle"))).toBeNull();
    expect(calls.at(-1)).toBe(true);
  });
});

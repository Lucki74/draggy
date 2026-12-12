// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import BrowserPane from "../browser/BrowserPane";
import { registerOverlay } from "../ui/overlays";
import { translations } from "../translations";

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

describe("BrowserPane", () => {
  it("keeps the page hidden and explains itself before anything is open", () => {
    render(<BrowserPane t={t} />);
    expect(screen.getByText(t("browserEmpty"))).toBeTruthy();
    expect(calls).toContainEqual({ x: 800, y: 80, width: 400, height: 600 });
    expect(calls.at(-1)).toBe(false);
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

  it("hides the close button on the last tab", async () => {
    render(<BrowserPane t={t} />);
    await act(async () => {});
    act(() => pushTabs([USER_TABS[0]]));
    expect(screen.queryByRole("button", { name: new RegExp(t("browserCloseTab")) })).toBeNull();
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
  let needed: (() => void) | null;

  beforeEach(() => {
    localStorage.clear();
    driverStatus = MISSING;
    sendProgress = null;
    needed = null;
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
      onNeeded: vi.fn((callback: () => void) => {
        needed = callback;
        return () => {
          needed = null;
        };
      }),
    };
    Object.assign((window as unknown as { draggy: object }).draggy, { browserDriver: driver });
  });

  /** A fresh driver store and pane, so no test inherits another's "Not now" or request. */
  async function renderPane() {
    vi.resetModules();
    const store = await import("../app/browserDriver");
    const { default: Pane } = await import("../browser/BrowserPane");
    render(<Pane t={t} />);
    await act(async () => {});
    act(() => pushState(PAGE));
    return store;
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
  });

  it("hides the native page behind the card, and brings it back on the user's tab", async () => {
    await renderPane();
    await openSetup();
    expect(setupTab()?.getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("tab", { name: /SQLite/ }).getAttribute("aria-selected")).toBe("false");
    expect(calls.at(-1)).toBe(false);
    expect(screen.getByText(t("browserSetupAddress"))).toBeTruthy();
    const facts = screen.getAllByRole("listitem").map((item) => item.textContent);
    expect(facts).toEqual([
      "SHA-256 verified · Official Google build 131.0.6778.85, pinned in Draggy. A 160 MB download, about 400 MB on disk",
      "Stored on this computer · /data/browser/chrome-for-testing",
      "On demand (0 RAM once it quits) · Starts at the agent's first browser step. Quits when the agent closes it, about 5 minutes after its last step, or when Draggy quits",
      "Isolated profile · Separate from your personal Chrome, its cookies and its history",
      "Vision captioner off by default · The agent reads the page structure and accessibility tree first",
    ]);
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
    expect(localStorage.getItem("draggy_browser_setup_dismissed")).toBe("1");

    cleanup();
    await renderPane();
    await openSetup();
    expect(screen.getByText(t("browserSetupTitle"))).toBeTruthy();
    expect(driver.install).not.toHaveBeenCalled();
  });

  it("opens the setup when the agent needs Chrome, and downloads nothing", async () => {
    const store = await renderPane();
    store.watchBrowserDriverNeeds(() => {});
    await act(async () => needed?.());
    expect(setupTab()?.getAttribute("aria-selected")).toBe("true");
    expect(screen.getByText(t("browserSetupTitle"))).toBeTruthy();
    expect(calls.at(-1)).toBe(false);
    expect(driver.install).not.toHaveBeenCalled();
  });

  it("stays on the user's tab when the agent needs Chrome after Not now", async () => {
    localStorage.setItem("draggy_browser_setup_dismissed", "1");
    const store = await renderPane();
    store.watchBrowserDriverNeeds(() => {});
    await act(async () => needed?.());
    expect(setupTab()?.getAttribute("aria-selected")).toBe("false");
    expect(screen.queryByText(t("browserSetupTitle"))).toBeNull();
    expect(calls.at(-1)).toBe(true);
    expect(localStorage.getItem("draggy_browser_setup_dismissed")).toBe("1");
  });

  it("states the size while an install from Settings is running", async () => {
    driverStatus = { ...MISSING, state: "installing" };
    await renderPane();
    await openSetup();
    expect(screen.getAllByRole("listitem")[0].textContent).toContain("A 160 MB download, about 400 MB on disk");
    expect(screen.getByRole("button", { name: t("cancel") })).toBeTruthy();
  });

  it("never offers it on Windows, which drives WebView2", async () => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
    const store = await renderPane();
    store.watchBrowserDriverNeeds(() => {});
    await act(async () => needed?.());
    expect(setupTab()).toBeNull();
    expect(screen.queryByText(t("browserSetupTitle"))).toBeNull();
    expect(calls.at(-1)).toBe(true);
  });
});

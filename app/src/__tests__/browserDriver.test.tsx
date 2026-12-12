// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";
import type { BrowserDriverInstallResult, BrowserDriverProgress, BrowserDriverStatus } from "../types";

/** The store behind the agent's browser tools and the settings row: status, install progress, failures and removal. */

const SETUP = { version: "131.0.6778.85", bytes: 160_000_000, diskBytes: 400_000_000, platform: "mac-arm64", sha256: "ab", folder: "/data/browser/chrome-for-testing" };
const MISSING: BrowserDriverStatus = { state: "missing", ...SETUP };
const READY: BrowserDriverStatus = { state: "ready", engine: "chrome-for-testing", version: "131.0.6778.85" };

let status: BrowserDriverStatus;
let finishInstall: (result: BrowserDriverInstallResult) => void;
let sendProgress: ((progress: BrowserDriverProgress) => void) | null;
let api: Record<string, ReturnType<typeof vi.fn>>;
let needed: (() => void) | null;

beforeEach(() => {
  vi.resetModules();
  status = MISSING;
  sendProgress = null;
  needed = null;
  api = {
    status: vi.fn(async () => status),
    install: vi.fn(
      () =>
        new Promise<BrowserDriverInstallResult>((resolve) => {
          finishInstall = resolve;
        }),
    ),
    cancel: vi.fn(async () => ({ success: true })),
    remove: vi.fn(async () => {
      status = MISSING;
      return { success: true };
    }),
    onProgress: vi.fn((callback: (progress: BrowserDriverProgress) => void) => {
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
  (window as unknown as { draggy: unknown }).draggy = { browserDriver: api };
});

afterEach(() => {
  delete (window as unknown as { draggy?: unknown }).draggy;
});

/** A fresh copy of the store, so no test starts from another's state. */
async function mount() {
  const store = await import("../app/browserDriver");
  const hook = renderHook(() => store.useBrowserDriver());
  await act(() => store.refreshBrowserDriver());
  return { store, hook };
}

/** Starts an install and returns a function that ends it with `result`, then waits for the store to settle. */
async function startInstall(store: typeof import("../app/browserDriver")) {
  let running: Promise<void> = Promise.resolve();
  act(() => {
    running = store.installBrowserDriver();
  });
  await act(async () => {});
  return async (result: BrowserDriverInstallResult) => {
    await act(async () => {
      finishInstall(result);
      await running;
    });
  };
}

describe("the browser driver store", () => {
  it("shows the status the main process reports", async () => {
    const { hook } = await mount();
    expect(hook.result.current.status).toEqual(MISSING);
  });

  it("offers the agent's browser tools before Chrome is set up, where it can be", async () => {
    const { store } = await mount();
    expect(store.browserToolsOffered(MISSING)).toBe(true);
    expect(store.browserToolsOffered({ state: "installing", ...SETUP })).toBe(true);
    expect(store.browserToolsOffered(READY)).toBe(true);
    expect(store.browserToolsOffered({ state: "unavailable", reason: "arch" })).toBe(false);
    expect(store.browserToolsOffered({ state: "loading" })).toBe(false);
  });

  it("publishes progress while installing, then reads the status again", async () => {
    const { store, hook } = await mount();
    const finish = await startInstall(store);
    expect(hook.result.current.installing).toBe(true);

    act(() => sendProgress?.({ phase: "download", received: 40, total: 100 }));
    expect(hook.result.current.progress).toEqual({ phase: "download", received: 40, total: 100 });

    status = READY;
    await finish({ success: true });
    expect(hook.result.current).toMatchObject({ status: READY, installing: false, progress: null, failure: null });
    expect(sendProgress).toBeNull();
  });

  it("joins a running install instead of starting a second", async () => {
    const { store } = await mount();
    const finish = await startInstall(store);
    act(() => void store.installBrowserDriver());
    expect(api.install).toHaveBeenCalledTimes(1);
    await finish({ success: true });
  });

  it("does not call a cancelled install a failure", async () => {
    const { store, hook } = await mount();
    const finish = await startInstall(store);
    await act(() => store.cancelBrowserDriver());
    expect(api.cancel).toHaveBeenCalled();
    await finish({ success: false, error: "cancelled" });
    expect(hook.result.current.failure).toBeNull();
    expect(hook.result.current.status).toEqual(MISSING);
  });

  it("keeps why an install failed", async () => {
    const { store, hook } = await mount();
    const finish = await startInstall(store);
    await finish({ success: false, error: "checksum", detail: "sha256 mismatch" });
    expect(hook.result.current.failure).toBe("checksum");
  });

  it("opens the pane on the setup when the agent needs Chrome, and downloads nothing", async () => {
    localStorage.clear();
    const { store, hook } = await mount();
    const openPane = vi.fn();
    const stop = store.watchBrowserDriverNeeds(openPane);
    api.status.mockClear();
    await act(async () => needed?.());
    expect(openPane).toHaveBeenCalledTimes(1);
    expect(hook.result.current.setupRequested).toBe(true);
    expect(api.status).toHaveBeenCalled();
    expect(api.install).not.toHaveBeenCalled();

    act(() => store.consumeBrowserDriverSetupRequest());
    expect(hook.result.current.setupRequested).toBe(false);
    stop();
    expect(needed).toBeNull();
  });

  it("keeps Not now across restarts: the agent's later attempts open nothing", async () => {
    localStorage.clear();
    const { store, hook } = await mount();
    act(() => store.dismissBrowserDriverSetup());

    vi.resetModules();
    const again = await mount();
    const openPane = vi.fn();
    again.store.watchBrowserDriverNeeds(openPane);
    await act(async () => needed?.());
    expect(openPane).not.toHaveBeenCalled();
    expect(again.hook.result.current.setupRequested).toBe(false);
    expect(localStorage.getItem("draggy_browser_setup_dismissed")).toBe("1");
    expect(api.install).not.toHaveBeenCalled();
    expect(hook.result.current.setupRequested).toBe(false);
  });

  it("reads the status again after removing", async () => {
    status = READY;
    const { store, hook } = await mount();
    expect(hook.result.current.status).toEqual(READY);
    await act(() => store.removeBrowserDriver());
    expect(api.remove).toHaveBeenCalled();
    expect(hook.result.current.status).toEqual(MISSING);
  });
});

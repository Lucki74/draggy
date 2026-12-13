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
let sendStatus: ((status: BrowserDriverStatus) => void) | null;
let api: Record<string, ReturnType<typeof vi.fn>>;

beforeEach(() => {
  vi.resetModules();
  status = MISSING;
  sendProgress = null;
  sendStatus = null;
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
    onStatus: vi.fn((callback: (status: BrowserDriverStatus) => void) => {
      sendStatus = callback;
      return () => {
        sendStatus = null;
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
  it("takes a status main announces, such as a launch that found no sandbox, without asking again", async () => {
    status = READY;
    const { store, hook } = await mount();
    expect(store.browserDriverReady(hook.result.current.status)).toBe(true);
    const blocked: BrowserDriverStatus = { state: "unavailable", reason: "sandbox", cause: "appArmor", installed: true };
    act(() => sendStatus?.(blocked));
    expect(hook.result.current.status).toEqual(blocked);
    expect(store.browserAbsence(hook.result.current.status)).toBe("unavailable");
    expect(api.status).toHaveBeenCalledTimes(1);
  });

  it("keeps a status main announces while a read is in flight over that read's older reply", async () => {
    status = READY;
    const { store, hook } = await mount();
    let answer: (status: BrowserDriverStatus) => void = () => {};
    api.status.mockImplementationOnce(() => new Promise((resolve) => (answer = resolve)));
    let reading: Promise<void> = Promise.resolve();
    act(() => {
      reading = store.refreshBrowserDriver();
    });
    const blocked: BrowserDriverStatus = { state: "unavailable", reason: "sandbox", cause: "appArmor", installed: true };
    act(() => sendStatus?.(blocked));
    await act(async () => {
      answer(READY);
      await reading;
    });
    expect(hook.result.current.status).toEqual(blocked);
  });

  it("shows the status the main process reports", async () => {
    const { store, hook } = await mount();
    expect(hook.result.current.status).toEqual(MISSING);
    expect(store.browserDriverReady(hook.result.current.status)).toBe(false);
  });

  it("offers the agent's browser tools only once Chrome is installed, and the setup only while it is not", async () => {
    const { store } = await mount();
    const installing: BrowserDriverStatus = { state: "installing", ...SETUP };
    const unavailable: BrowserDriverStatus = { state: "unavailable", reason: "arch" };
    const webview: BrowserDriverStatus = { state: "ready", engine: "webview2", version: null };
    expect([MISSING, installing, READY, webview, unavailable].map(store.browserDriverReady)).toEqual([false, false, true, true, false]);
    expect([MISSING, installing, READY, webview, unavailable].map((status) => store.browserDriverSetup(status) !== null)).toEqual([
      true,
      true,
      false,
      false,
      false,
    ]);
  });

  it("offers neither tools nor setup where Chrome's sandbox cannot start, and tells the model only then", async () => {
    const { store } = await mount();
    const installing: BrowserDriverStatus = { state: "installing", ...SETUP };
    const arch: BrowserDriverStatus = { state: "unavailable", reason: "arch" };
    const blocked: BrowserDriverStatus = { state: "unavailable", reason: "sandbox", cause: "appArmor", installed: true };
    const all = [MISSING, installing, READY, arch, blocked];
    expect(all.map(store.browserDriverReady)).toEqual([false, false, true, false, false]);
    expect(all.map((status) => store.browserDriverSetup(status))).toEqual([MISSING, installing, null, null, null]);
    expect(all.map(store.browserSandboxBlocked)).toEqual([null, null, null, null, blocked]);
    expect(all.map(store.browserAbsence)).toEqual(["notSetUp", "notSetUp", undefined, undefined, "unavailable"]);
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
    expect(store.browserDriverReady(hook.result.current.status)).toBe(true);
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

  describe("when an install started before this page loaded", () => {
    const INSTALLING: BrowserDriverStatus = { state: "installing", ...SETUP };

    beforeEach(() => {
      vi.useFakeTimers();
      status = INSTALLING;
    });
    afterEach(() => vi.useRealTimers());

    async function waitForStatus() {
      await act(() => vi.advanceTimersByTimeAsync(1000));
    }

    it("hears its progress and reads the status again when it ends", async () => {
      const { hook } = await mount();
      expect(hook.result.current.installing).toBe(true);
      act(() => sendProgress?.({ phase: "download", received: 40, total: 100 }));
      expect(hook.result.current.progress).toEqual({ phase: "download", received: 40, total: 100 });

      status = READY;
      await waitForStatus();
      expect(hook.result.current).toMatchObject({ status: READY, installing: false, progress: null });
      expect(sendProgress).toBeNull();
    });

    it("returns to the setup when it is cancelled", async () => {
      const { store, hook } = await mount();
      await act(() => store.cancelBrowserDriver());
      status = MISSING;
      await waitForStatus();
      expect(hook.result.current).toMatchObject({ status: MISSING, installing: false, failure: null });
    });
  });

  it("does not listen twice to an install this window started", async () => {
    const { store } = await mount();
    const finish = await startInstall(store);
    status = { state: "installing", ...SETUP };
    await act(() => store.refreshBrowserDriver());
    expect(api.onProgress).toHaveBeenCalledTimes(1);
    status = READY;
    await finish({ success: true });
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

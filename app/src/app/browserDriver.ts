/** The browser the agent's tools drive, as the renderer sees it: WebView2 on Windows, a pinned Chrome for Testing on
 * macOS and Linux once the user downloads it. One status shared by the agent's tool list and the settings row. */
import { useSyncExternalStore } from "react";
import { logRendererError, swallowed } from "../logger";
import type { ToolEnvironment } from "../tools/registry";
import type {
  BrowserDriverInstallResult,
  BrowserDriverProgress,
  BrowserDriverSetup,
  BrowserDriverStatus,
  BrowserSandboxBlocked,
} from "../types";

export type BrowserDriverFailure = Exclude<NonNullable<BrowserDriverInstallResult["error"]>, "cancelled">;

export interface BrowserDriverState {
  status: BrowserDriverStatus | { state: "loading" };
  installing: boolean;
  /** The running install's last progress event, null before the first one. */
  progress: BrowserDriverProgress | null;
  /** Why the last install failed. A cancelled install is not a failure. */
  failure: BrowserDriverFailure | null;
}

export const BROWSER_DRIVER_FAILURE_KEYS: Record<BrowserDriverFailure, string> = {
  offline: "agentBrowserOffline",
  checksum: "agentBrowserChecksum",
  http: "agentBrowserFailed",
  busy: "agentBrowserFailed",
  failed: "agentBrowserFailed",
};

export const browserDriverMegabytes = (bytes: number) => String(Math.ceil(bytes / 1_000_000));

// Windows always has WebView2, so its tools are offered at once, before the main process answers.
const WINDOWS = typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent);

let state: BrowserDriverState = {
  status: WINDOWS ? { state: "ready", engine: "webview2", version: null } : { state: "loading" },
  installing: false,
  progress: null,
  failure: null,
};
const listeners = new Set<() => void>();

function publish(next: Partial<BrowserDriverState>) {
  state = { ...state, ...next };
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useBrowserDriver(): BrowserDriverState {
  return useSyncExternalStore(subscribe, () => state);
}

export function browserDriverReady(status: BrowserDriverState["status"]): boolean {
  return status.state === "ready";
}

/** What setting up Chrome for Testing costs and where it goes, while it is missing or installing. */
export function browserDriverSetup(status: BrowserDriverState["status"]): BrowserDriverSetup | null {
  return status.state === "missing" || status.state === "installing" ? status : null;
}

/** Chrome's sandbox cannot start on this system, so there is nothing to set up and only an explanation to show. */
export function browserSandboxBlocked(status: BrowserDriverState["status"]): BrowserSandboxBlocked | null {
  return status.state === "unavailable" && status.reason === "sandbox" ? status : null;
}

export const BROWSER_SANDBOX_CAUSE_KEYS: Record<BrowserSandboxBlocked["cause"], string> = {
  appArmor: "agentBrowserNoSandboxAppArmor",
  usernsOff: "agentBrowserNoSandboxUsernsOff",
  other: "agentBrowserNoSandboxOther",
};

/** What the model hears about a browser it cannot use. An Intel Mac, with no build at all, hears nothing. */
export function browserAbsence(status: BrowserDriverState["status"]): ToolEnvironment["browserAbsence"] {
  if (browserDriverSetup(status)) return "notSetUp";
  return browserSandboxBlocked(status) ? "unavailable" : undefined;
}

let heard: DriverApi | null = null;
let announced = 0;

export async function refreshBrowserDriver(): Promise<void> {
  const api = window.draggy?.browserDriver;
  if (!api) return;
  if (heard !== api) {
    heard = api;
    // A launch that finds no sandbox turns the browser off, and the tools, the pane and Settings must all hear it.
    api.onStatus((status) => {
      announced += 1;
      publish({ status });
    });
  }
  try {
    const before = announced;
    const status = await api.status();
    // An announcement that landed while this read was in flight is newer than its reply.
    if (announced === before) publish({ status });
    if (status.state === "installing") void follow(api, () => installEnds(api));
  } catch (error) {
    logRendererError("browser-driver", "status failed", error);
  }
}

type DriverApi = NonNullable<NonNullable<typeof window.draggy>["browserDriver"]>;

let install: Promise<void> | null = null;

/** Publishes progress until `run` settles, then reads the status again. A second call joins the running one. */
function follow(api: DriverApi, run: () => Promise<BrowserDriverFailure | null>): Promise<void> {
  install ??= (async () => {
    publish({ installing: true, progress: null, failure: null });
    const stopListening = api.onProgress((progress) => publish({ progress }));
    try {
      publish({ failure: await run() });
    } catch (error) {
      logRendererError("browser-driver", "install failed", error);
      publish({ failure: "failed" });
    } finally {
      stopListening();
      await refreshBrowserDriver();
      install = null;
      publish({ installing: false, progress: null });
    }
  })();
  return install;
}

// An install begun before a reload sends no result to this page, so its end shows only in the status.
async function installEnds(api: DriverApi): Promise<null> {
  do await new Promise((resolve) => setTimeout(resolve, 1000));
  while ((await api.status()).state === "installing");
  return null;
}

/** Downloads Chrome for Testing; call it only after the user agreed. */
export function installBrowserDriver(): Promise<void> {
  const api = window.draggy?.browserDriver;
  if (!api) return Promise.resolve();
  return follow(api, async () => {
    const result = await api.install();
    return result.success || result.error === "cancelled" ? null : (result.error ?? "failed");
  });
}

/** The running install then ends as `cancelled` and reads the status again. */
export async function cancelBrowserDriver(): Promise<void> {
  await window.draggy?.browserDriver?.cancel().catch(swallowed("browser-driver", "the main process already logged this call"));
}

export async function removeBrowserDriver(): Promise<void> {
  const api = window.draggy?.browserDriver;
  if (!api) return;
  try {
    const answer = await api.remove();
    if (!answer.success) logRendererError("browser-driver", "remove failed", answer.error ?? "");
  } catch (error) {
    logRendererError("browser-driver", "remove failed", error);
  }
  await refreshBrowserDriver();
}

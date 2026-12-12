/** The browser the agent's tools drive, as the renderer sees it: WebView2 on Windows, a pinned Chrome for Testing on
 * macOS and Linux once the user downloads it. One status shared by the agent's tool list and the settings row. */
import { useSyncExternalStore } from "react";
import { logRendererError, logSwallow, swallowed } from "../logger";
import type {
  BrowserDriverInstallResult,
  BrowserDriverProgress,
  BrowserDriverSetup,
  BrowserDriverStatus,
} from "../types";

export type BrowserDriverFailure = Exclude<NonNullable<BrowserDriverInstallResult["error"]>, "cancelled">;

export interface BrowserDriverState {
  status: BrowserDriverStatus | { state: "loading" };
  installing: boolean;
  /** The running install's last progress event, null before the first one. */
  progress: BrowserDriverProgress | null;
  /** Why the last install failed. A cancelled install is not a failure. */
  failure: BrowserDriverFailure | null;
  /** The agent needed Chrome for Testing; the Browser pane opens its setup card once and clears this. */
  setupRequested: boolean;
}

export const BROWSER_DRIVER_FAILURE_KEYS: Record<BrowserDriverFailure, string> = {
  offline: "agentBrowserOffline",
  checksum: "agentBrowserChecksum",
  http: "agentBrowserFailed",
  busy: "agentBrowserFailed",
  failed: "agentBrowserFailed",
};

export const browserDriverMegabytes = (bytes: number) => String(Math.ceil(bytes / 1_000_000));

const DISMISSED_KEY = "draggy_browser_setup_dismissed";

function readDismissed(): boolean {
  try {
    return localStorage.getItem(DISMISSED_KEY) === "1";
  } catch (error) {
    logSwallow("browser-driver", error, "storage is unreadable, so the setup card shows");
    return false;
  }
}

function saveDismissed(dismissed: boolean) {
  try {
    if (dismissed) localStorage.setItem(DISMISSED_KEY, "1");
    else localStorage.removeItem(DISMISSED_KEY);
  } catch (error) {
    logSwallow("browser-driver", error, "unsaved, the choice lasts until the app quits");
  }
}

// Windows always has WebView2, so its tools are offered at once, before the main process answers.
const WINDOWS = typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent);

let state: BrowserDriverState = {
  status: WINDOWS ? { state: "ready", engine: "webview2", version: null } : { state: "loading" },
  installing: false,
  progress: null,
  failure: null,
  setupRequested: false,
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

/** The agent's browser tools are offered once Chrome for Testing is there or can be set up. Before setup a call
 * fails at once and asks the Browser pane for the setup card. */
export function browserToolsOffered(status: BrowserDriverState["status"]): boolean {
  return status.state === "ready" || browserDriverSetup(status) !== null;
}

/** What setting up Chrome for Testing costs and where it goes, while it is missing or installing. */
export function browserDriverSetup(status: BrowserDriverState["status"]): BrowserDriverSetup | null {
  return status.state === "missing" || status.state === "installing" ? status : null;
}

export async function refreshBrowserDriver(): Promise<void> {
  const api = window.draggy?.browserDriver;
  if (!api) return;
  try {
    publish({ status: await api.status() });
  } catch (error) {
    logRendererError("browser-driver", "status failed", error);
  }
}

let install: Promise<void> | null = null;

/** Downloads Chrome for Testing; call it only after the user agreed. A second call joins the running install. */
export function installBrowserDriver(): Promise<void> {
  const api = window.draggy?.browserDriver;
  if (!api) return Promise.resolve();
  install ??= (async () => {
    publish({ installing: true, progress: null, failure: null });
    const stopListening = api.onProgress((progress) => publish({ progress }));
    try {
      const result = await api.install();
      publish({ failure: result.success || result.error === "cancelled" ? null : (result.error ?? "failed") });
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

/** "Not now": the agent's later attempts no longer open the card. The pane's Agent setup tab still offers it. */
export function dismissBrowserDriverSetup(): void {
  saveDismissed(true);
  publish({ setupRequested: false });
}

/** Opens the Browser pane on its setup card each time the agent tries to browse without Chrome, unless the user
 * said "Not now". Nothing downloads until the user presses the card's button. */
export function watchBrowserDriverNeeds(openPane: () => void): () => void {
  return (
    window.draggy?.browserDriver?.onNeeded?.(() => {
      if (readDismissed()) return;
      openPane();
      publish({ setupRequested: true });
      void refreshBrowserDriver();
    }) ?? (() => {})
  );
}

export function consumeBrowserDriverSetupRequest(): void {
  publish({ setupRequested: false });
}

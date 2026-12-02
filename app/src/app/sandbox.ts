/** The Linux sandbox VM as the renderer sees it: one status shared by the chat notice, the settings page and the
 * agent's tool environment. Other systems answer `none` and nothing here changes how they run commands. */
import { useEffect, useSyncExternalStore } from "react";
import { logRendererError, swallowed } from "../logger";
import type { SandboxStatus } from "../types";

export interface SandboxState {
  status: SandboxStatus;
  installing: boolean;
  /** Why the last setup failed, as the main process said it. */
  failure: string | null;
  /** Why the VM did not boot although setup is done. The next boot that works clears it. */
  bootFailure: string | null;
}

let state: SandboxState = { status: { state: "none" }, installing: false, failure: null, bootFailure: null };
const listeners = new Set<() => void>();

function publish(next: Partial<SandboxState>) {
  state = { ...state, ...next };
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useSandbox(): SandboxState {
  return useSyncExternalStore(subscribe, () => state);
}

export async function refreshSandbox(): Promise<void> {
  const api = window.draggy?.sandbox;
  if (!api) return;
  try {
    publish({ status: await api.status() });
  } catch (error) {
    logRendererError("sandbox", "status failed", error);
  }
}

/** Downloads and sets up the VM. Call it only after the user agreed to the download. */
export async function installSandbox(): Promise<void> {
  const api = window.draggy?.sandbox;
  if (!api || state.installing) return;
  publish({ installing: true, failure: null });
  try {
    const answer = await api.install();
    publish({ failure: answer.success ? null : (answer.error ?? "") });
  } catch (error) {
    logRendererError("sandbox", "install failed", error);
    publish({ failure: String(error) });
  } finally {
    publish({ installing: false });
    await refreshSandbox();
  }
}

/** What the agent is told: commands go to the VM, or ask first because none can start. Undefined off Linux. */
export function commandSandbox(status: SandboxStatus): "vm" | "none" | undefined {
  if (status.state === "none") return undefined;
  return status.state === "ready" ? "vm" : "none";
}

/** A VM's first start takes seconds, so it boots as soon as a chat that can run commands is open. */
export function useVmBoot(chat: {
  ready: boolean;
  runsCommands: boolean;
  workspaceId: string;
  chatId?: string;
  chatFolder: boolean;
  network: boolean;
}): void {
  const { ready, runsCommands, workspaceId, chatId, chatFolder, network } = chat;
  useEffect(() => {
    if (!ready || !runsCommands) return;
    void window.draggy?.sandbox
      ?.prepare(workspaceId, { chatId, chatFolder, vmNetwork: network })
      .then((answer) => publish({ bootFailure: answer.success ? null : (answer.error ?? null) }))
      .catch(swallowed("sandbox", "the first command boots the VM instead"));
  }, [ready, runsCommands, workspaceId, chatId, chatFolder, network]);
}

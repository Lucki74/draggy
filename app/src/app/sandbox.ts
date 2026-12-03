/** The command sandbox as the renderer sees it, a VM on Linux and a WSL container on Windows: one status shared by
 * the chat notice, the first-run setup, the settings page and the agent's tool environment. macOS answers `none` and
 * nothing here changes how it runs commands. */
import { useEffect, useSyncExternalStore } from "react";
import { logRendererError, swallowed } from "../logger";
import type { CommandSandbox } from "../tools/registry";
import type { SandboxGitNotice, SandboxStatus } from "../types";

export interface SandboxState {
  status: SandboxStatus;
  installing: boolean;
  /** Why the last setup failed, as the main process said it. */
  failure: string | null;
  /** WSL's step failed while Windows reported no internet, which the notice says in place of the exit code. */
  wslOffline: boolean;
  /** Why the VM did not boot although setup is done. The next boot that works clears it. */
  bootFailure: string | null;
  /** The open chat's project, whose git notice shows. */
  workspaceId: string | null;
  /** What a sandbox did to git, by project. */
  gitNotices: Record<string, SandboxGitNotice>;
}

let state: SandboxState = {
  status: { state: "none" },
  installing: false,
  failure: null,
  wslOffline: false,
  bootFailure: null,
  workspaceId: null,
  gitNotices: {},
};
const listeners = new Set<() => void>();
let resumed = false;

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
    const status = await api.status();
    publish({ status });
    // WSL's step ran, from the installer or the notice, so the download goes on by itself, once, right away or after
    // the restart: a failure stays in the notice with its button.
    if (status.state === "missing" && status.resume === true && !resumed) {
      resumed = true;
      void installSandbox();
    }
  } catch (error) {
    logRendererError("sandbox", "status failed", error);
  }
}

/** Windows: runs the installer's WSL step, which shows Windows' administrator prompt. Call it only after the user
 * agreed. A No at the prompt changes nothing; when no restart is needed, the download follows at once. */
export async function installWsl(): Promise<void> {
  const api = window.draggy?.sandbox;
  if (!api || state.installing) return;
  publish({ installing: true, failure: null, wslOffline: false });
  let installed = false;
  try {
    const answer = await api.installWsl();
    installed = answer.success;
    publish({
      failure: answer.success || answer.declined === true ? null : (answer.error ?? ""),
      wslOffline: answer.offline === true,
    });
  } catch (error) {
    logRendererError("sandbox", "WSL install failed", error);
    publish({ failure: String(error) });
  } finally {
    publish({ installing: false });
    await refreshSandbox();
  }
  // The user agreed to the download with WSL, so it follows at once unless Windows waits for a restart.
  if (installed && state.status.state === "missing") await installSandbox();
}

/** Downloads and sets up the VM. Call it only after the user agreed to the download. */
export async function installSandbox(): Promise<void> {
  const api = window.draggy?.sandbox;
  if (!api || state.installing) return;
  publish({ installing: true, failure: null, wslOffline: false });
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

/** Keeps what core reported about git in a project, after each command and when a chat opens. */
export function publishGitNotice(workspaceId: string, notice: SandboxGitNotice | null | undefined): void {
  if (!Array.isArray(notice?.planted) || !Array.isArray(notice.changed)) return;
  publish({ gitNotices: { ...state.gitNotices, [workspaceId]: notice } });
}

/** The open chat's git notice, when a sandbox made or changed a repository or Draggy's git is off there. */
export function useGitNotice(): SandboxGitNotice | null {
  const { workspaceId, gitNotices } = useSandbox();
  const notice = workspaceId === null ? undefined : gitNotices[workspaceId];
  if (!notice || (notice.planted.length === 0 && notice.changed.length === 0 && notice.gitOff === null)) return null;
  return notice;
}

/** Where the model's commands run on Linux and Windows: the sandbox, on this computer after a yes because no sandbox
 * can start, or on this computer without asking in YOLO. The prompt, the notice and the boot all read this. Undefined
 * on macOS. */
export function commandSandbox(status: SandboxStatus, yolo: boolean): CommandSandbox | undefined {
  if (status.state === "none") return undefined;
  if (yolo) return "host";
  return status.state === "ready" ? "vm" : "none";
}

/** A VM's first start takes seconds, so it boots as soon as a chat whose commands go to it is open. The chat's git
 * notice is read then too, since an earlier VM may have left a repository. */
export function useVmBoot(chat: {
  commands: CommandSandbox | undefined;
  runsCommands: boolean;
  workspaceId: string;
  chatId?: string;
  chatFolder: boolean;
  network: boolean;
}): void {
  const { commands, runsCommands, workspaceId, chatId, chatFolder, network } = chat;
  useEffect(() => {
    publish({ workspaceId });
    if (!runsCommands) return;
    void window.draggy?.sandbox
      ?.gitNotice(workspaceId, { chatId, chatFolder })
      .then((notice) => publishGitNotice(workspaceId, notice))
      .catch(swallowed("sandbox", "the next command reports the git notice"));
  }, [runsCommands, workspaceId, chatId, chatFolder]);
  useEffect(() => {
    if (commands !== "vm" || !runsCommands) return;
    void window.draggy?.sandbox
      ?.prepare(workspaceId, { chatId, chatFolder, vmNetwork: network })
      .then((answer) => publish({ bootFailure: answer.success ? null : (answer.error ?? null) }))
      .catch(swallowed("sandbox", "the first command boots the VM instead"));
  }, [commands, runsCommands, workspaceId, chatId, chatFolder, network]);
}

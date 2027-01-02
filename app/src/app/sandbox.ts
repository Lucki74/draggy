/** The command sandbox as the renderer sees it, a VM on Linux and Apple silicon Macs and a WSL container on Windows:
 * one status shared by the chat notice, the first-run setup, the settings page and the agent's tool environment. An
 * Intel Mac has no sandbox and answers `macos`. */
import { useEffect, useSyncExternalStore } from "react";
import { logRendererError, swallowed } from "../logger";
import type { CommandSandbox } from "../tools/registry";
import type { SandboxGitNotice, SandboxProgress, SandboxSetupFailure, SandboxStatus, SandboxTierId, SandboxTierInfo } from "../types";

export interface SandboxState {
  status: SandboxStatus;
  /** A status check is out, so another is not sent. */
  checking: boolean;
  installing: boolean;
  /** Why the last setup failed, as the main process said it. */
  failure: string | null;
  /** The reason core gave for `failure`, which the texts for people come from. */
  failureReason: SandboxSetupFailure | null;
  /** How far the running setup's download is, null before its first report. */
  progress: SandboxProgress | null;
  /** WSL's step failed while Windows reported no internet, which the notice says in place of the exit code. */
  wslOffline: boolean;
  /** Why the VM did not boot although setup is done. The next boot that works clears it. */
  bootFailure: string | null;
  /** The project's file that leads to a git repository on another computer, when that is the reason. */
  bootGitAway: string | null;
  /** The open chat's project, whose git notice shows. */
  workspaceId: string | null;
  /** What a sandbox did to git, by project. */
  gitNotices: Record<string, SandboxGitNotice>;
}

/** macOS, known before the status arrives: commands run on the Mac until its sandbox VM is ready, and on an Intel Mac
 * always, so texts can say so from the start. */
export const NO_SANDBOX = typeof navigator !== "undefined" && /Macintosh|Mac OS X/i.test(navigator.userAgent);

let state: SandboxState = {
  status: { state: "loading" },
  checking: false,
  installing: false,
  failure: null,
  failureReason: null,
  progress: null,
  wslOffline: false,
  bootFailure: null,
  bootGitAway: null,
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

/** Asks for the status. `fresh` makes WSL be asked again at once instead of core answering from a recent failure. `ask`
 * asks WSL, which boots its VM, even when the sandbox was never set up here. */
export async function refreshSandbox(fresh = false, ask = false): Promise<void> {
  const api = window.draggy?.sandbox;
  if (!api) return;
  publish({ checking: true });
  try {
    const status = await api.status(fresh ? { fresh } : ask ? { ask } : undefined);
    publish({ status });
    // WSL's step ran, from the installer or the notice, so the download goes on by itself, once, right away or after
    // the restart: a failure stays in the notice with its button.
    if (status.state === "missing" && status.resume === true && !resumed) {
      resumed = true;
      void installSandbox();
    }
  } catch (error) {
    logRendererError("sandbox", "status failed", error);
  } finally {
    publish({ checking: false });
  }
}

/** A sandbox that did not answer may answer now. Asks again in the background, so the turn goes on with what is known;
 * core answers from its last check until 30 s have passed, so a broken WSL is not asked on every message. */
export function recheckSandbox(): void {
  if (state.status.state === "failed" && !state.checking) void refreshSandbox();
}

/** The setup that is running, WSL's step and the download after it as one, so a command can wait for all of it. */
let setup: Promise<void> | null = null;

/** Starts a setup unless one runs, and resolves when it ends. `installing` stays true until the status after it is read. */
function startSetup(run: (api: NonNullable<Window["draggy"]>["sandbox"]) => Promise<void>): Promise<void> {
  const api = window.draggy?.sandbox;
  if (!api) return Promise.resolve();
  setup ??= (async () => {
    publish({ installing: true, failure: null, failureReason: null, progress: null, wslOffline: false });
    const stopListening = api.onProgress?.((progress) => publish({ progress }));
    try {
      await run(api);
    } finally {
      stopListening?.();
      setup = null;
      publish({ installing: false, progress: null });
    }
  })();
  return setup;
}

/** Resolves when the running setup ends, at once when none runs. */
export function whenSetUp(): Promise<void> {
  return setup ?? Promise.resolve();
}

/** Windows: runs the installer's WSL step, which shows Windows' administrator prompt. Call it only after the user
 * agreed. A No at the prompt changes nothing; when no restart is needed, the download follows at once. */
export function installWsl(): Promise<void> {
  return startSetup(async (api) => {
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
    }
    await refreshSandbox();
    // The user agreed to the download with WSL, so it follows at once unless Windows waits for a restart.
    if (installed && state.status.state === "missing") await download(api);
  });
}

/** Downloads and sets up the VM. Call it only after the user agreed to the download. */
export function installSandbox(): Promise<void> {
  return startSetup(download);
}

/** Switches a set-up sandbox to `tier`. Core saves the tier only once its image is in place, so commands keep running
 * in the tier before during the download and after one that fails. Call it only after the user agreed to the download. */
export function switchSandboxTier(tier: SandboxTierId): Promise<void> {
  return startSetup((api) => download(api, tier));
}

/** The setup a status asks for: WSL's step first where WSL is missing, else the download. */
export function setUpSandbox(): Promise<void> {
  return state.status.state === "needsWsl" ? installWsl() : installSandbox();
}

/** The first-run setup's step: reads the status, picks `tier` when given, then sets up whatever is missing. A ready
 * sandbox switches to `tier` with the download first; Intel Mac and unavailable sandboxes are left as they are, and so
 * is everything when core refuses the tier. */
export async function ensureSandbox(fresh = false, tier?: SandboxTierId): Promise<void> {
  if (fresh || state.status.state === "loading") await refreshSandbox(fresh);
  if (tier && state.status.state === "ready" && state.status.selectedTier !== tier) return switchSandboxTier(tier);
  if (tier && !(await chooseSandboxTier(tier))) return;
  if (["missing", "needsWsl", "failed"].includes(state.status.state)) await setUpSandbox();
}

/** Picks the tier the next setup downloads, without downloading, then reads the status that now names it. False
 * when core refused it, as for a tier not published yet; `failure` then says why. */
export async function chooseSandboxTier(tier: SandboxTierId): Promise<boolean> {
  const api = window.draggy?.sandbox;
  if (!api) return false;
  if (state.status.selectedTier === tier) return true;
  // Checking until the status names the tier, so the setup's line does not flash a failure meanwhile.
  publish({ checking: true });
  let answer: Awaited<ReturnType<typeof api.setTier>>;
  try {
    answer = await api.setTier(tier);
  } catch (error) {
    logRendererError("sandbox", "tier choice failed", error);
    answer = { success: false, error: String(error) };
  }
  if (!answer.success) {
    publish({ checking: false, failure: answer.error ?? "", failureReason: answer.failure ?? null });
    return false;
  }
  // The failure named the tier before, so it says nothing about this one.
  publish({ failure: null, failureReason: null });
  await refreshSandbox();
  return true;
}

/** Every tier the status names, for Setup and Settings; empty before the status arrives and on an Intel Mac. */
export function sandboxTiers(status: SandboxStatus): SandboxTierInfo[] {
  return status.tiers ?? [];
}

/** The packages of the tier the VM boots, once it is ready, so the prompt can name the tools already there. */
export function sandboxTools(status: SandboxStatus): string[] | undefined {
  if (status.state !== "ready" || !status.tier) return undefined;
  return sandboxTiers(status).find((tier) => tier.id === status.tier)?.packages;
}

async function download(api: NonNullable<Window["draggy"]>["sandbox"], tier?: SandboxTierId): Promise<void> {
  try {
    const answer = await (tier ? api.install(tier) : api.install());
    publish(
      answer.success || answer.cancelled
        ? { failure: null, failureReason: null }
        : { failure: answer.error ?? "", failureReason: answer.failure ?? null },
    );
  } catch (error) {
    logRendererError("sandbox", "install failed", error);
    publish({ failure: String(error) });
  }
  await refreshSandbox();
}

/** Stops the running download. The setup then ends as if it had not been asked for. */
export function cancelSandboxDownload(): void {
  void window.draggy?.sandbox?.cancelInstall?.().catch((error: unknown) => logRendererError("sandbox", "cancel failed", error));
}

/** What a removal resolves to while a command still runs in the sandbox. */
export const SANDBOX_BUSY = "sandboxRemoveBusy";

/** Deletes the downloaded sandbox, only after the user confirmed. Resolves to why it failed, null when it worked. */
export async function removeSandbox(): Promise<string | null> {
  const api = window.draggy?.sandbox;
  if (!api) return null;
  let failure: string | null = null;
  try {
    const answer = await api.remove();
    if (!answer.success) failure = answer.busy ? SANDBOX_BUSY : (answer.error ?? "");
  } catch (error) {
    logRendererError("sandbox", "removal failed", error);
    failure = String(error);
  }
  if (failure === null) publish({ failure: null, failureReason: null, bootFailure: null, bootGitAway: null });
  await refreshSandbox();
  return failure;
}

/** The state of Draggy's own sandbox, also while commands go to Docker or an SSH host. */
export function ownSandbox(status: SandboxStatus): SandboxStatus {
  return status.vmState ? ({ ...status, state: status.vmState } as SandboxStatus) : status;
}

/** The tier to offer when the chosen one is not published: Minimal, which every release since the first has carried. */
export function tierInstead({ status, failureReason }: SandboxState): SandboxTierInfo | null {
  if (failureReason?.reason !== "notPublished" || !failureReason.tier || failureReason.tier === "minimal") return null;
  if (ownSandbox(status).state === "ready") return null;
  return sandboxTiers(status).find((tier) => tier.id === "minimal" && tier.pinned) ?? null;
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

/** Where the model's commands run: the sandbox, on this computer after a yes because no sandbox can start, on this
 * computer without asking in YOLO, or on an Intel Mac. Undefined until the status is read: a Mac then offers no command tools,
 * Linux and Windows send commands to the sandbox, which waits or asks by its own rules. The prompt, the notice and
 * the boot all read this. */
export function commandSandbox(
  status: SandboxStatus,
  yolo: boolean,
  setup: Pick<SandboxState, "installing" | "failure"> = { installing: false, failure: null },
): CommandSandbox | undefined {
  if (status.state === "loading") return undefined;
  if (status.state === "macos") return "mac";
  // YOLO runs commands outside the sandbox, even a ready one, and never waits for a setup.
  if (yolo) return "host";
  if (status.state === "ready") return "vm";
  // A setup that runs makes commands wait for it, and otherwise the state names why commands ask.
  if (setup.installing) return "settingUp";
  if (status.state === "failed" || status.state === "unavailable") return status.state;
  return setup.failure === null ? "notSetUp" : "failed";
}

/** Where a turn's commands run, read at its start and before each command. Only a Mac waits for the status: elsewhere
 * the WSL probe can take a minute, and a turn that starts first goes on as before. */
export async function commandPlace(yolo: boolean): Promise<CommandSandbox | undefined> {
  if (state.status.state === "loading" && NO_SANDBOX) await refreshSandbox();
  return commandSandbox(state.status, yolo, state);
}

/** Boots the open chat's VM again, for the button beside a boot failure. */
let lastBoot: (() => Promise<void>) | null = null;

export async function retryBoot(): Promise<void> {
  publish({ checking: true });
  try {
    await lastBoot?.();
  } catch (error) {
    logRendererError("sandbox", "boot failed", error);
  } finally {
    publish({ checking: false });
  }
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
    lastBoot = async () => {
      const answer = await window.draggy?.sandbox?.prepare(workspaceId, { chatId, chatFolder, vmNetwork: network });
      if (!answer) return;
      const failed = answer.success ? null : answer;
      publish({ bootFailure: failed?.error ?? null, bootGitAway: failed?.gitAway ?? null });
    };
    void lastBoot().catch(swallowed("sandbox", "the first command boots the VM instead"));
  }, [commands, runsCommands, workspaceId, chatId, chatFolder, network]);
}

/** True when SandboxNotice or SandboxGitNotice has something to say, so the Code tab can turn into a warning. */
export function useSandboxAlert(yolo = false): boolean {
  const sandbox = useSandbox();
  const git = useGitNotice();
  const { status, failure, bootFailure } = sandbox;
  const commands = commandSandbox(status, yolo, sandbox);
  if (git) return true;
  if (commands === "vm" && bootFailure !== null) return true;
  if (commands === "settingUp" || (commands === "failed" && failure !== null)) return true;
  return !(status.state === "loading" || status.state === "macos" || status.state === "ready");
}

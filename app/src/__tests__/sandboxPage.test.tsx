// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import fixture from "../../../shared/fixtures/sandbox/setup-failures.json";
import { SandboxNotice } from "../chat/SandboxNotice";
import SandboxPage from "../settings/SandboxPage";
import { sandboxFailureText } from "../settings/sandboxFailure";
import { SETTINGS_GROUPS } from "../settings/pages";
import { installSandbox, refreshSandbox, removeSandbox, useVmBoot } from "../app/sandbox";
import { translations } from "../translations";
import type { AppSettings, SandboxProgress, SandboxSetupFailure, SandboxStatus, SandboxTierInfo } from "../types";

/** The Sandbox page of Settings: what it says in each state and the way on from it, the disk space and the removal. */

const en = (key: string) => translations.en[key];

const tiers = (["minimal", "standard", "full"] as const).map((id, index): SandboxTierInfo => ({
  id,
  packages: ["git"],
  downloadBytes: [186_000_000, 452_000_000, 573_000_000][index],
  pinned: true,
}));
const missing: SandboxStatus = { state: "missing", bytes: 491_000_000, selectedTier: "standard", tier: null, tiers };
const ready: SandboxStatus = { state: "ready", selectedTier: "standard", tier: "standard", tiers };

type Answer = { success: boolean; busy?: boolean; error?: string; failure?: SandboxSetupFailure; cancelled?: boolean; gitAway?: string };

function fakeApi(status: SandboxStatus) {
  let hear: (progress: SandboxProgress) => void = () => {};
  const api = {
    status: vi.fn(async (_options?: { fresh?: boolean }): Promise<SandboxStatus> => status),
    install: vi.fn(async (): Promise<Answer> => ({ success: true })),
    installWsl: vi.fn(async (): Promise<Answer> => ({ success: true })),
    setTier: vi.fn(async (): Promise<Answer> => ({ success: true })),
    cancelInstall: vi.fn(async (): Promise<Answer> => ({ success: true })),
    remove: vi.fn(async (): Promise<Answer> => ({ success: true })),
    storage: vi.fn(async (): Promise<{ bytes: number | null; freeBytes: number | null }> => ({ bytes: 4_600_000_000, freeBytes: 40_000_000_000 })),
    prepare: vi.fn(async (): Promise<Answer> => ({ success: true })),
    gitNotice: vi.fn(async () => null),
    onProgress: vi.fn((callback: typeof hear) => {
      hear = callback;
      return () => {
        hear = () => {};
      };
    }),
  };
  vi.stubGlobal("draggy", { sandbox: api });
  return { api, progress: (received: number, total: number) => act(() => hear({ received, total })) };
}

const settings = { language: "en", sandboxNetwork: false } as AppSettings;

async function open(status: SandboxStatus) {
  const fake = fakeApi(status);
  await act(async () => {
    render(<SandboxPage settings={settings} onUpdate={vi.fn()} t={en} />);
  });
  return fake;
}

const button = (name: string) => screen.queryByRole("button", { name }) as HTMLButtonElement | null;
const text = () => document.body.textContent ?? "";

async function click(name: string) {
  await act(async () => {
    fireEvent.click(button(name)!);
  });
}

/** Answers the open dialog, whose confirm button can share its name with the one that opened it. */
async function confirm(name: string) {
  await act(async () => {
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name }));
  });
}

afterEach(async () => {
  // The store outlives a test, so a removal that works clears what the last one left in it.
  fakeApi(ready);
  await act(async () => {
    await removeSandbox();
  });
  cleanup();
  vi.unstubAllGlobals();
});

describe("the page in each state", () => {
  it("is not among the pages of Chat and Code, since both use it", () => {
    expect(SETTINGS_GROUPS.find((group) => group.id === "safety")?.pages.map((page) => page.id)).toContain("sandbox");
  });

  it("says only that it checks before the status arrives", async () => {
    await open({ state: "loading" });
    expect(screen.getByText(en("sandboxChecking"))).toBeTruthy();
    expect(screen.queryByRole("switch")).toBeNull();
    expect(button(en("sandboxRemove"))).toBeNull();
  });

  it("asks WSL itself when opened, which a start without a sandbox does not", async () => {
    const { api } = await open(missing);
    expect(api.status).toHaveBeenLastCalledWith({ ask: true });
    await refreshSandbox();
    expect(api.status).toHaveBeenLastCalledWith(undefined);
  });

  it("explains an Intel Mac and offers nothing to set up", async () => {
    await open({ state: "macos" });
    expect(screen.getByText(en("sandboxIntelMac"))).toBeTruthy();
    expect(button(en("sandboxSetUp"))).toBeNull();
    expect(button(en("sandboxTryAgain"))).toBeNull();
  });

  it("names why the sandbox cannot start and looks again on the button", async () => {
    const { api } = await open({ state: "unavailable", reason: "noKvm" });
    expect(text()).toContain("/dev/kvm is missing");
    api.status.mockResolvedValue(ready);
    await click(en("sandboxTryAgain"));
    expect(api.status).toHaveBeenLastCalledWith({ fresh: true });
    expect(screen.getByText(en("sandboxReadyHint"))).toBeTruthy();
  });

  it("keeps the small letter of macOS at the start of a reason", async () => {
    await open({ state: "unavailable", reason: "launcherBlocked" });
    expect(text()).toContain("macOS did not let the sandbox launcher start.");
  });

  it("sets WSL up only after a yes", async () => {
    const { api } = await open({ state: "needsWsl", reason: "noWsl", bytes: 467_000_000, selectedTier: "standard", tiers });
    expect(text()).toContain("WSL is not installed.");
    await click(en("sandboxWslSetUp"));
    expect(api.installWsl).not.toHaveBeenCalled();
    await confirm(en("sandboxWslSetUp"));
    expect(api.installWsl).toHaveBeenCalledTimes(1);
  });

  it("shows what a WSL that does not work said", async () => {
    await open({ state: "failed", error: "E_UNEXPECTED" });
    expect(screen.getByText(en("sandboxStateNotWorking"))).toBeTruthy();
    expect(text()).toContain("E_UNEXPECTED");
    expect(button(en("sandboxTryAgain"))).toBeTruthy();
  });

  it("downloads only after a yes, then shows how far it is and that it unpacks", async () => {
    const { api, progress } = await open(missing);
    expect(screen.getByText(en("sandboxStateMissing"))).toBeTruthy();
    expect(text()).toContain("491 MB");
    let finish: (answer: Answer) => void = () => {};
    api.install.mockReturnValue(new Promise((resolve) => (finish = resolve)));
    await click(en("sandboxSetUp"));
    expect(api.install).not.toHaveBeenCalled();
    await confirm(en("sandboxConfirmDownload"));
    const bar = () => screen.getByRole("progressbar").getAttribute("aria-valuenow");
    expect(screen.getByText(en("sandboxStateSettingUp"))).toBeTruthy();
    expect(bar()).toBeNull();
    progress(245_500_000, 491_000_000);
    expect(bar()).toBe("50");
    expect(screen.getByText("246 / 491 MB")).toBeTruthy();
    expect(button(en("sandboxRemove"))?.disabled).toBe(true);
    progress(491_000_000, 491_000_000);
    expect(bar()).toBeNull();
    expect(screen.getByText(en("sandboxUnpacking"))).toBeTruthy();
    api.status.mockResolvedValue(ready);
    await act(async () => finish({ success: true }));
    expect(screen.queryByRole("progressbar")).toBeNull();
    expect(screen.getByText(en("sandboxReadyHint"))).toBeTruthy();
  });

  it("stops a download on Cancel and shows no failure, but offers no Cancel while it unpacks", async () => {
    const { api, progress } = await open(missing);
    let finish: (answer: Answer) => void = () => {};
    api.install.mockReturnValue(new Promise((resolve) => (finish = resolve)));
    await click(en("sandboxSetUp"));
    await confirm(en("sandboxConfirmDownload"));
    expect(button(en("cancel"))).toBeNull();
    progress(491_000_000, 491_000_000);
    expect(button(en("cancel"))).toBeNull();
    progress(1_000_000, 491_000_000);
    await click(en("cancel"));
    expect(api.cancelInstall).toHaveBeenCalledTimes(1);
    await act(async () => finish({ success: false, cancelled: true }));
    expect(screen.getByText(en("sandboxStateMissing"))).toBeTruthy();
    expect(screen.queryByText(en("onbSandboxFailed"))).toBeNull();
    expect(button(en("sandboxSetUp"))).toBeTruthy();
  });

  it("says where commands run instead with Docker picked, and still shows Draggy's own sandbox below", async () => {
    await open({ ...ready, backend: "docker", vmState: "missing", bytes: 491_000_000 } as SandboxStatus);
    expect(screen.getByText(en("sandboxStateMissing"))).toBeTruthy();
    cleanup();
    await open({ ...ready, backend: "docker", vmState: "ready" });
    expect(text()).toContain("Commands run in Docker.");
  });

  it("starts the open chat's sandbox again after one that did not boot", async () => {
    const { api } = await open(ready);
    api.prepare.mockResolvedValue({ success: false, error: "the guest agent did not answer" });
    await act(async () => {
      renderHook(() => useVmBoot({ commands: "vm", runsCommands: true, workspaceId: "w", chatFolder: false, network: false }));
    });
    expect(screen.getByText(en("sandboxStateNotStarted"))).toBeTruthy();
    expect(text()).toContain("the guest agent did not answer");
    api.prepare.mockResolvedValue({ success: false, error: "in English", gitAway: "/p/.git" });
    await click(en("sandboxTryAgain"));
    expect(text()).toContain(en("sandboxBootGitAway").replace("{path}", "/p/.git"));
    expect(text()).not.toContain("in English");
    api.prepare.mockResolvedValue({ success: true });
    await click(en("sandboxTryAgain"));
    expect(api.prepare).toHaveBeenCalledTimes(3);
    expect(screen.getByText(en("sandboxReadyHint"))).toBeTruthy();
  });
});

describe("a setup that failed", () => {
  const notPublished: Answer = {
    success: false,
    error: "https://github.com/x/y/draggy-sandbox-standard.ext4.zst: 404 Not Found",
    failure: { reason: "notPublished", tier: "standard" },
  };

  it.each(fixture.cases)("words $name for people", ({ failure, text: expected }) => {
    const reason = failure as SandboxSetupFailure;
    expect(sandboxFailureText({ failure: "raw", failureReason: reason, wslOffline: false }, en, "en")).toBe(expected);
  });

  it("offers to try again and to set up Minimal, which is published", async () => {
    const { api } = await open(missing);
    api.install.mockResolvedValue(notPublished);
    await act(async () => {
      await installSandbox();
    });
    expect(text()).toContain("The files for Standard are not on Draggy's download page yet.");
    expect(text()).not.toContain("404");
    await click(en("sandboxTryAgain"));
    expect(api.install).toHaveBeenCalledTimes(2);
    expect(api.setTier).not.toHaveBeenCalled();

    api.install.mockResolvedValue({ success: true });
    api.status.mockResolvedValue({ ...missing, selectedTier: "minimal" });
    await click("Use Minimal instead (186 MB)");
    expect(api.setTier).toHaveBeenCalledWith("minimal");
    expect(api.install).toHaveBeenCalledTimes(3);
  });

  it("forgets the failure once other tools are picked", async () => {
    const { api } = await open(missing);
    api.install.mockResolvedValue(notPublished);
    await act(async () => {
      await installSandbox();
    });
    api.status.mockResolvedValue({ ...missing, bytes: 225_000_000, selectedTier: "minimal" });
    await act(async () => {
      fireEvent.click(screen.getByRole("radio", { name: /^Minimal/ }));
    });
    expect(text()).not.toContain("not on Draggy's download page");
    expect(button(en("sandboxSetUp"))).toBeTruthy();
    expect(text()).toContain("Download: 225 MB.");
  });

  it("does not offer Minimal when Minimal is what failed, or for another reason", async () => {
    const { api } = await open(missing);
    for (const failure of [{ reason: "notPublished", tier: "minimal" }, { reason: "offline", detail: "dns" }] as const) {
      api.install.mockResolvedValue({ success: false, error: "x", failure });
      await act(async () => {
        await installSandbox();
      });
      expect(button(en("sandboxTryAgain"))).toBeTruthy();
      expect(screen.queryByRole("button", { name: /instead/ })).toBeNull();
    }
  });

  it("says the same in the chat's notice, which opens the page", async () => {
    const { api } = await open(missing);
    api.install.mockResolvedValue(notPublished);
    await act(async () => {
      await installSandbox();
    });
    cleanup();
    const onOpenSettings = vi.fn();
    render(<SandboxNotice t={en} onOpenSettings={onOpenSettings} />);
    expect(screen.getByRole("status").textContent).toContain("Setup failed: the files for Standard are not on Draggy's download page yet.");
    fireEvent.click(button(en("sandboxOpenSettings"))!);
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
  });
});

describe("the disk space", () => {
  it("shows what the sandbox takes and removes it only after a yes that names what is lost", async () => {
    const { api } = await open(ready);
    expect(text()).toContain("The sandbox takes 4.6 GB. 40.0 GB is free on this computer.");
    await click(en("sandboxRemove"));
    expect(screen.getByRole("dialog").textContent).toContain("everything commands installed in it");
    expect(api.remove).not.toHaveBeenCalled();
    api.status.mockResolvedValue(missing);
    api.storage.mockResolvedValue({ bytes: 0, freeBytes: 44_600_000_000 });
    await confirm(en("sandboxRemove"));
    expect(api.remove).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(text()).toContain("44.6 GB is free"));
    expect(screen.getByText(en("sandboxStateMissing"))).toBeTruthy();
    expect(button(en("sandboxRemove"))).toBeNull();
  });

  it("reads the space again after a removal, when a look during it still found files", async () => {
    const { api } = await open(ready);
    let finish: (answer: Answer) => void = () => {};
    api.remove.mockReturnValue(new Promise((resolve) => (finish = resolve)));
    api.status.mockResolvedValue(missing);
    api.storage.mockResolvedValue({ bytes: 39_000_000, freeBytes: 44_000_000_000 });
    await click(en("sandboxRemove"));
    await confirm(en("sandboxRemove"));
    await act(async () => void refreshSandbox());
    await waitFor(() => expect(text()).toContain("The sandbox takes 39 MB."));
    api.storage.mockResolvedValue({ bytes: 0, freeBytes: 44_600_000_000 });
    await act(async () => finish({ success: true }));
    await waitFor(() => expect(text()).not.toContain("39 MB"));
  });

  it("shows why a removal failed and keeps the button", async () => {
    const { api } = await open(ready);
    api.remove.mockResolvedValue({ success: false, error: "WSL did not list its images, so nothing was removed." });
    await click(en("sandboxRemove"));
    await confirm(en("sandboxRemove"));
    expect(text()).toContain("nothing was removed");
    expect(button(en("sandboxRemove"))?.disabled).toBe(false);
  });

  it("says that a running command kept the sandbox from being removed", async () => {
    const { api } = await open(ready);
    api.remove.mockResolvedValue({ success: false, busy: true, error: "A command is still running." });
    await click(en("sandboxRemove"));
    await confirm(en("sandboxRemove"));
    expect(text()).toContain(en("sandboxRemoveBusy"));
    expect(button(en("sandboxRemove"))?.disabled).toBe(false);
  });

  it("does not make up a size on Windows, where WSL keeps the image", async () => {
    const { api } = await open(ready);
    api.storage.mockResolvedValue({ bytes: null, freeBytes: 40_000_000_000 });
    cleanup();
    await act(async () => {
      render(<SandboxPage settings={settings} onUpdate={vi.fn()} t={en} />);
    });
    expect(text()).toContain(en("sandboxDiskWsl"));
  });
});

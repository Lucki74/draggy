// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { SandboxGitNotice, SandboxNotice } from "../chat/SandboxNotice";
import SandboxPage from "../settings/SandboxPage";
import { commandPlace, commandSandbox, installSandbox, publishGitNotice, recheckSandbox, refreshSandbox, useSandbox, useVmBoot, whenSetUp } from "../app/sandbox";
import { translations } from "../translations";
import type { AppSettings, SandboxGitNotice as GitNotice, SandboxStatus } from "../types";

/** The Linux sandbox VM in the renderer: the notice that names why commands ask first, the download that waits for a
 * yes, the boot when a chat opens, and the network setting. */

const t = (key: string) => key;

async function withStatus(status: SandboxStatus) {
  const api = {
    status: vi.fn(async (_options?: { fresh?: boolean }): Promise<SandboxStatus> => status),
    install: vi.fn(async () => ({ success: true })),
    installWsl: vi.fn(
      async (): Promise<{ success: boolean; error?: string; declined?: boolean; offline?: boolean }> => ({ success: true }),
    ),
    prepare: vi.fn(async (): Promise<{ success: boolean; error?: string; gitAway?: string | null }> => ({ success: true })),
    gitNotice: vi.fn(async (): Promise<GitNotice | null> => null),
  };
  vi.stubGlobal("draggy", { sandbox: api });
  await act(async () => {
    await refreshSandbox();
  });
  return api;
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("the notice when no VM can run commands", () => {
  it("names the missing download and installs only after a yes", async () => {
    const api = await withStatus({ state: "missing", bytes: 164_000_000 });
    render(<SandboxNotice t={t} />);
    expect(screen.getByRole("status").textContent).toContain("sandboxFallback sandboxMissing");
    fireEvent.click(screen.getByRole("button", { name: "sandboxSetUp" }));
    expect(screen.getByText("sandboxConfirmTitle")).toBeTruthy();
    expect(api.install).not.toHaveBeenCalled();
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "sandboxConfirmDownload" }));
    });
    expect(api.install).toHaveBeenCalledTimes(1);
  });

  it("says in YOLO that commands run here without asking", async () => {
    await withStatus({ state: "unavailable", reason: "noKvm" });
    render(<SandboxNotice t={t} yolo />);
    expect(screen.getByRole("status").textContent).toContain("sandboxFallbackYolo sandboxUnavailableNoKvm");
  });

  it("names the reason a VM cannot start and offers no download", async () => {
    await withStatus({ state: "unavailable", reason: "noKvm" });
    render(<SandboxNotice t={t} />);
    expect(screen.getByRole("status").textContent).toContain("sandboxUnavailableNoKvm");
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("offers to check a launcher macOS stopped again, so allowing it needs no restart", async () => {
    const api = await withStatus({ state: "unavailable", reason: "launcherBlocked" });
    render(<SandboxNotice t={t} />);
    expect(screen.getByRole("status").textContent).toContain("sandboxUnavailableLauncherBlocked");
    api.status.mockResolvedValue({ state: "ready" });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "sandboxTryAgain" }));
    });
    expect(api.status).toHaveBeenLastCalledWith({ fresh: true });
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("says nothing when the VM is ready or the system is a Mac, which has no sandbox", async () => {
    await withStatus({ state: "ready" });
    const { container, unmount } = render(<SandboxNotice t={t} />);
    expect(container.textContent).toBe("");
    unmount();
    await withStatus({ state: "macos" });
    expect(render(<SandboxNotice t={t} />).container.textContent).toBe("");
  });
});

describe("setting the sandbox up from the chat", () => {
  const missing = { state: "missing", bytes: 164_000_000 } as const;
  const idle = { installing: false, failure: null };

  it("names the state of the sandbox for every status, setup and mode", () => {
    const table: [SandboxStatus, { installing: boolean; failure: string | null }, string | undefined, string | undefined][] = [
      [{ state: "loading" }, idle, undefined, undefined],
      [{ state: "macos" }, idle, "mac", "mac"],
      // YOLO runs commands outside the sandbox, even a ready one, and does not wait for a setup.
      [{ state: "ready" }, idle, "vm", "host"],
      [{ state: "ready" }, { installing: true, failure: "old" }, "vm", "host"],
      [missing, { installing: true, failure: null }, "settingUp", "host"],
      [{ state: "needsWsl", reason: "noWsl", bytes: 1 }, { installing: true, failure: null }, "settingUp", "host"],
      [missing, idle, "notSetUp", "host"],
      [{ state: "needsWsl", reason: "wslOld", bytes: 1 }, idle, "notSetUp", "host"],
      [missing, { installing: false, failure: "the image hash did not match" }, "failed", "host"],
      [{ state: "failed", error: "E_UNEXPECTED" }, idle, "failed", "host"],
      [{ state: "unavailable", reason: "noKvm" }, idle, "unavailable", "host"],
      // An old setup failure does not hide what stops the sandbox now.
      [{ state: "unavailable", reason: "restartPending" }, { installing: false, failure: "0x1" }, "unavailable", "host"],
    ];
    for (const [status, setup, asks, yolo] of table) {
      expect([commandSandbox(status, false, setup), commandSandbox(status, true, setup)]).toEqual([asks, yolo]);
    }
  });

  it("says while setup runs that commands wait for it, then lets a waiting command run in it", async () => {
    const api = await withStatus(missing);
    let finish = (_: { success: boolean }) => {};
    api.install.mockReturnValue(new Promise((resolve) => (finish = resolve)));
    render(<SandboxNotice t={t} />);
    let started: Promise<void> = Promise.resolve();
    act(() => {
      started = installSandbox();
    });
    expect(screen.getByRole("status").textContent).toBe("sandboxSettingUp");
    expect(screen.queryByRole("button")).toBeNull();
    expect(await commandPlace(false)).toBe("settingUp");
    let settled = false;
    const waiting = whenSetUp().then(() => (settled = true));
    api.status.mockResolvedValue({ state: "ready" });
    await act(async () => finish({ success: true }));
    await waiting;
    await started;
    expect(settled).toBe(true);
    // The status after the setup is read before the wait ends, so the command goes to the sandbox.
    expect(await commandPlace(false)).toBe("vm");
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("shows a failed setup with its error and Try again, which sets up again without asking twice", async () => {
    const api = await withStatus(missing);
    api.install.mockResolvedValue({ success: false, error: "the image hash did not match" } as { success: boolean });
    render(<SandboxNotice t={t} />);
    await act(async () => {
      await installSandbox();
    });
    expect(screen.getByRole("status").textContent).toBe("sandboxSetupFailed the image hash did not match sandboxSetupFailedAsks sandboxTryAgain");
    expect(await commandPlace(false)).toBe("failed");
    api.install.mockResolvedValue({ success: true });
    api.status.mockResolvedValue({ state: "ready" });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "sandboxTryAgain" }));
    });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.install).toHaveBeenCalledTimes(2);
    expect(await commandPlace(false)).toBe("vm");
  });
});

describe("a sandbox that did not answer", () => {
  const noAnswer = { state: "failed", error: "wslc.exe did not answer in 90 s" } as const;

  it("says it did not answer rather than that it is missing, and asks again at once on the button", async () => {
    const api = await withStatus(noAnswer);
    render(<SandboxNotice t={t} />);
    expect(screen.getByRole("status").textContent).toContain("sandboxNoAnswer wslc.exe did not answer in 90 s");
    api.status.mockResolvedValue({ state: "ready" });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "sandboxTryAgain" }));
    });
    expect(api.status).toHaveBeenLastCalledWith({ fresh: true });
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("does not say it did not answer when WSL answered with an error", async () => {
    await withStatus({ state: "failed", error: "Catastrophic failure. Error code: Wsl/Service/E_UNEXPECTED" });
    const en = (key: string) => (translations.en as Record<string, string>)[key] ?? key;
    for (const yolo of [false, true]) {
      const { unmount } = render(<SandboxNotice t={en} yolo={yolo} />);
      const text = screen.getByRole("status").textContent ?? "";
      expect(text).not.toMatch(/did not answer|WSL said/);
      expect(text).toContain("Wsl/Service/E_UNEXPECTED");
      unmount();
    }
    expect(en("sandboxNoAnswerRefused")).not.toMatch(/did not answer/);
  });

  it("is looked at again in the background, and the turn after it answers runs commands in it", async () => {
    const api = await withStatus(noAnswer);
    const { result } = renderHook(() => useSandbox());
    let answer: (status: SandboxStatus) => void = () => {};
    api.status.mockImplementation(() => new Promise((resolve) => (answer = resolve)));
    recheckSandbox();
    recheckSandbox();
    expect(api.status).toHaveBeenCalledTimes(2);
    expect(api.status).toHaveBeenLastCalledWith(undefined);
    expect(commandSandbox(result.current.status, false)).toBe("failed");
    await act(async () => answer({ state: "ready" }));
    expect(commandSandbox(result.current.status, false)).toBe("vm");
  });

  it("is not looked at again when it cannot fix itself", async () => {
    for (const status of [
      { state: "unavailable", reason: "noVirtualization" },
      { state: "needsWsl", reason: "noWsl", bytes: 1 },
      { state: "ready" },
    ] as const) {
      const api = await withStatus(status);
      recheckSandbox();
      expect(api.status).toHaveBeenCalledTimes(1);
    }
  });
});

describe("setting up the sandbox on Windows", () => {
  /** Presses the notice's WSL button and says yes in the dialog. */
  async function setUpWsl() {
    fireEvent.click(screen.getByRole("button", { name: "sandboxWslSetUp" }));
    await act(async () => {
      fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "sandboxWslSetUp" }));
    });
  }

  it("offers WSL's step when WSL is missing or too old, and runs it once only after a yes", async () => {
    for (const [reason, text] of [
      ["noWsl", "sandboxUnavailableNoWsl"],
      ["wslOld", "sandboxUnavailableWslOld"],
    ] as const) {
      const api = await withStatus({ state: "needsWsl", reason, bytes: 154_000_000 });
      const { unmount } = render(<SandboxNotice t={t} />);
      expect(screen.getByRole("status").textContent).toContain(`sandboxFallback ${text}`);
      fireEvent.click(screen.getByRole("button", { name: "sandboxWslSetUp" }));
      expect(screen.getByText("sandboxWslConfirmTitle")).toBeTruthy();
      fireEvent.click(screen.getAllByRole("button", { name: "cancel" })[0]);
      expect(api.installWsl).not.toHaveBeenCalled();
      await setUpWsl();
      expect(api.installWsl).toHaveBeenCalledTimes(1);
      expect(api.install).not.toHaveBeenCalled();
      unmount();
    }
  });

  it("does nothing on a second press while WSL's step runs", async () => {
    const api = await withStatus({ state: "needsWsl", reason: "noWsl", bytes: 154_000_000 });
    let finish = (_: { success: boolean }) => {};
    api.installWsl.mockReturnValue(new Promise((resolve) => (finish = resolve)));
    render(<SandboxNotice t={t} />);
    await setUpWsl();
    expect(screen.getByRole("status").textContent).toBe("sandboxSettingUp");
    expect(screen.queryByRole("button")).toBeNull();
    expect(api.installWsl).toHaveBeenCalledTimes(1);
    await act(async () => finish({ success: true }));
  });

  it("names the restart WSL waits for, and goes on with the download when there is none", async () => {
    const api = await withStatus({ state: "needsWsl", reason: "noWsl", bytes: 154_000_000 });
    render(<SandboxNotice t={t} />);
    api.status.mockResolvedValue({ state: "unavailable", reason: "restartPending" });
    await setUpWsl();
    expect(screen.getByRole("status").textContent).toContain("sandboxUnavailableRestartPending");
    expect(screen.queryByRole("button")).toBeNull();
    expect(api.install).not.toHaveBeenCalled();

    const straight = await withStatus({ state: "needsWsl", reason: "noWsl", bytes: 154_000_000 });
    straight.status.mockResolvedValue({ state: "missing", bytes: 154_000_000 });
    await setUpWsl();
    await waitFor(() => expect(straight.install).toHaveBeenCalledTimes(1));
  });

  it("leaves the notice as it was after a No at the administrator prompt, and shows a real failure", async () => {
    const api = await withStatus({ state: "needsWsl", reason: "noWsl", bytes: 154_000_000 });
    const { container } = render(<SandboxNotice t={t} />);
    const before = container.textContent;
    api.installWsl.mockResolvedValue({ success: false, declined: true });
    await setUpWsl();
    expect(container.textContent).toBe(before);
    expect(screen.getByRole("button", { name: "sandboxWslSetUp" })).toBeTruthy();

    api.installWsl.mockResolvedValue({ success: false, error: "WSL's installer failed: exit code 0x1" });
    await setUpWsl();
    expect(screen.getByRole("status").textContent).toContain("sandboxSetupFailed WSL's installer failed: exit code 0x1");
    expect(api.installWsl).toHaveBeenCalledTimes(2);
    // Try again runs WSL's step once more, behind Windows' own prompt, without asking twice.
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "sandboxTryAgain" }));
    });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.installWsl).toHaveBeenCalledTimes(3);
    // A step that works clears the failure, so it does not carry into the next test.
    api.installWsl.mockResolvedValue({ success: true });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "sandboxTryAgain" }));
    });
  });

  it("shows the failure, then that Windows reports no internet, and offers to try again", async () => {
    const api = await withStatus({ state: "needsWsl", reason: "noWsl", bytes: 154_000_000 });
    render(<SandboxNotice t={t} />);
    api.installWsl.mockResolvedValue({ success: false, offline: true, error: "WSL's installer failed: exit code 0x1" });
    await setUpWsl();
    const text = screen.getByRole("status").textContent;
    expect(text).toContain("sandboxSetupFailed WSL's installer failed: exit code 0x1 sandboxWslOffline");
    api.installWsl.mockResolvedValue({ success: true });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "sandboxTryAgain" }));
    });
    expect(api.installWsl).toHaveBeenCalledTimes(2);
  });

  it("does not blame the internet for a download that fails after WSL's step did", async () => {
    const api = await withStatus({ state: "needsWsl", reason: "noWsl", bytes: 154_000_000 });
    render(<SandboxNotice t={t} />);
    api.installWsl.mockResolvedValue({ success: false, offline: true, error: "WSL's installer failed: exit code 0x1" });
    await setUpWsl();
    api.status.mockResolvedValue({ state: "missing", bytes: 154_000_000 });
    await act(async () => {
      await refreshSandbox();
    });
    api.install.mockResolvedValue({ success: false, error: "the image hash did not match" } as { success: boolean });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "sandboxTryAgain" }));
    });
    expect(api.install).toHaveBeenCalledTimes(1);
    const text = screen.getByRole("status").textContent;
    expect(text).toContain("sandboxSetupFailed the image hash did not match");
    expect(text).not.toContain("sandboxWslOffline");
  });

  it("offers WSL's step nowhere else: not on Linux or macOS, not once WSL is there", async () => {
    for (const status of [
      { state: "missing", bytes: 164_000_000 },
      { state: "unavailable", reason: "noKvm" },
      { state: "macos" },
      { state: "ready" },
      { state: "unavailable", reason: "noVirtualization" },
      { state: "failed", error: "E_UNEXPECTED" },
    ] as const) {
      await withStatus(status);
      const { unmount } = render(<SandboxNotice t={t} />);
      expect(screen.queryByRole("button", { name: "sandboxWslSetUp" })).toBeNull();
      unmount();
    }
  });

  it("goes on with the download after the restart only when WSL's step ran", async () => {
    const asked = await withStatus({ state: "missing", bytes: 154_000_000, resume: true });
    await waitFor(() => expect(asked.install).toHaveBeenCalledTimes(1));
    // A download that fails leaves the marker, so the status still says resume: it is not tried again on its own.
    asked.install.mockResolvedValue({ success: false });
    await act(async () => {
      await refreshSandbox();
    });
    expect(asked.install).toHaveBeenCalledTimes(1);
    const notAsked = await withStatus({ state: "missing", bytes: 154_000_000 });
    expect(notAsked.install).not.toHaveBeenCalled();
  });

  it("names the restart and missing virtualization, and offers nothing for them", async () => {
    for (const [status, text] of [
      [{ state: "unavailable", reason: "restartPending" }, "sandboxUnavailableRestartPending"],
      [{ state: "unavailable", reason: "noVirtualization" }, "sandboxUnavailableNoVirtualization"],
    ] as const) {
      await withStatus(status);
      const { unmount } = render(<SandboxNotice t={t} />);
      expect(screen.getByRole("status").textContent).toContain(text);
      expect(screen.queryByRole("button")).toBeNull();
      unmount();
    }
  });

  it("gives the prompt, the notice and the commands one answer for each Windows state", async () => {
    const windows = [
      { state: "needsWsl", reason: "noWsl", bytes: 154_000_000 },
      { state: "unavailable", reason: "restartPending" },
      { state: "failed", error: "E_UNEXPECTED" },
    ] as const;
    const places = { needsWsl: "notSetUp", unavailable: "unavailable", failed: "failed" } as const;
    for (const status of windows) {
      expect(commandSandbox(status, false)).toBe(places[status.state]);
      expect(commandSandbox(status, true)).toBe("host");
      await withStatus(status);
      const lead = status.state === "failed" ? "sandboxNoAnswer" : "sandboxFallback";
      for (const [yolo, text] of [[false, `${lead} `], [true, `${lead}Yolo `]] as const) {
        const { unmount } = render(<SandboxNotice t={t} yolo={yolo} />);
        expect(screen.getByRole("status").textContent).toContain(text);
        unmount();
      }
    }
  });
});

describe("booting the VM when a chat opens", () => {
  const chat = { commands: "vm" as const, runsCommands: true, workspaceId: "project-7", chatId: "chat-1", chatFolder: false, network: false };

  it("boots it for a chat that can run commands, with the network as set", async () => {
    const api = await withStatus({ state: "ready" });
    const { rerender } = renderHook((props) => useVmBoot(props), { initialProps: chat });
    expect(api.prepare).toHaveBeenLastCalledWith("project-7", { chatId: "chat-1", chatFolder: false, vmNetwork: false });
    rerender({ ...chat, network: true });
    expect(api.prepare).toHaveBeenLastCalledWith("project-7", { chatId: "chat-1", chatFolder: false, vmNetwork: true });
  });

  it("shows why a VM that is set up did not boot, until a boot works", async () => {
    const api = await withStatus({ state: "ready" });
    api.prepare.mockResolvedValueOnce({ success: false, error: "out of memory" });
    render(<SandboxNotice t={t} />);
    renderHook(() => useVmBoot(chat));
    expect((await screen.findByRole("status")).textContent).toBe("sandboxBootFailed out of memory");
    renderHook(() => useVmBoot({ ...chat, chatId: "chat-2" }));
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
  });

  it("says in one sentence that the project's repository is on another computer", async () => {
    const api = await withStatus({ state: "ready" });
    api.prepare.mockResolvedValueOnce({ success: false, error: "in English", gitAway: "/p/.git" });
    render(<SandboxNotice t={(key) => `${key} {path}`} />);
    renderHook(() => useVmBoot({ ...chat, chatId: "chat-4" }));
    expect((await screen.findByRole("status")).textContent).toBe("sandboxBootGitAway /p/.git");
    renderHook(() => useVmBoot({ ...chat, chatId: "chat-5" }));
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
  });

  it("does not show a boot failure in YOLO, where commands run on this computer", async () => {
    const api = await withStatus({ state: "ready" });
    api.prepare.mockResolvedValueOnce({ success: false, error: "out of memory" });
    const { rerender } = render(<SandboxNotice t={t} />);
    renderHook(() => useVmBoot({ ...chat, chatId: "chat-3" }));
    await screen.findByRole("status");
    rerender(<SandboxNotice t={t} yolo />);
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("leaves it alone when it is not set up or the chat runs no commands", async () => {
    const api = await withStatus({ state: "missing", bytes: 1 });
    renderHook(() => useVmBoot({ ...chat, commands: "notSetUp" }));
    renderHook(() => useVmBoot({ ...chat, runsCommands: false }));
    expect(api.prepare).not.toHaveBeenCalled();
  });

  it("boots none in YOLO, which runs commands on this computer even with a ready sandbox", async () => {
    const api = await withStatus({ state: "ready" });
    const { rerender } = renderHook((props) => useVmBoot(props), { initialProps: { ...chat, commands: commandSandbox({ state: "ready" }, true) } });
    expect(api.prepare).not.toHaveBeenCalled();
    rerender(chat);
    expect(api.prepare).toHaveBeenCalledTimes(1);
  });
});

describe("the network setting", () => {
  it("can be turned on and says what network on reaches", async () => {
    await withStatus({ state: "ready" });
    const onUpdate = vi.fn();
    render(<SandboxPage settings={{} as AppSettings} onUpdate={onUpdate} t={t} />);
    const toggle = screen.getByRole("switch", { name: "sandboxNetwork" });
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    fireEvent.click(toggle);
    expect(onUpdate).toHaveBeenCalledWith({ sandboxNetwork: true });
    expect(screen.getByText("sandboxNetworkHint")).toBeTruthy();
  });

  it("is not shown on a Mac, which has no sandbox", async () => {
    await withStatus({ state: "macos" });
    render(<SandboxPage settings={{} as AppSettings} onUpdate={vi.fn()} t={t} />);
    expect(screen.getByText("sandboxIntelMac")).toBeTruthy();
    expect(screen.queryByRole("switch")).toBeNull();
  });

  it.each([
    ["without /dev/kvm", "noKvm"],
    ["without a hypervisor", "noHypervisor"],
    ["on an old WSL", "wslOld"],
  ] as const)("is not shown where the sandbox cannot run, as %s", async (_where, reason) => {
    await withStatus({ state: "unavailable", reason });
    render(<SandboxPage settings={{} as AppSettings} onUpdate={vi.fn()} t={t} />);
    expect(screen.getByText("sandboxStateUnavailable")).toBeTruthy();
    expect(screen.queryByRole("switch")).toBeNull();
  });
});

describe("what a sandbox did to git", () => {
  const chat = { commands: "unavailable" as const, runsCommands: true, workspaceId: "project-7", chatId: "chat-1", chatFolder: false, network: false };
  const withValues = (key: string) => `${key} {path}{file}{error}{count}`;
  const none: GitNotice = { planted: [], changed: [], more: 0, gitOff: null };

  it("names each repository made or changed when the chat opens, with no VM running", async () => {
    const api = await withStatus({ state: "unavailable", reason: "noKvm" });
    api.gitNotice.mockResolvedValueOnce({
      planted: ["/p/.git"],
      changed: ["/p/lib/.git"],
      more: 0,
      gitOff: { reason: "unpinned", path: "/p/.git" },
    });
    render(<SandboxGitNotice t={withValues} />);
    renderHook(() => useVmBoot(chat));
    const lines = Array.from((await screen.findByRole("status")).children).map((line) => line.textContent);
    expect(lines).toEqual([
      "sandboxGitPlanted /p/.git{file}{error}{count}",
      "sandboxGitChanged /p/lib/.git{file}{error}{count}",
      "sandboxGitOffUnpinned /p/.git{file}{error}{count}",
    ]);
    expect(api.gitNotice).toHaveBeenCalledWith("project-7", { chatId: "chat-1", chatFolder: false });
  });

  it("gives each reason git is off its own words", async () => {
    await withStatus({ state: "ready" });
    renderHook(() => useVmBoot({ ...chat, workspaceId: "project-8" }));
    const { container } = render(<SandboxGitNotice t={withValues} />);
    const shown = (gitOff: GitNotice["gitOff"]) => {
      act(() => publishGitNotice("project-8", { ...none, gitOff }));
      return container.textContent;
    };
    expect(shown({ reason: "unreadable", file: "/d/sandbox-git.json", error: "bad json" })).toBe(
      "sandboxGitOffUnreadable {path}/d/sandbox-git.jsonbad json{count}",
    );
    expect(shown({ reason: "away", path: "/p/.git" })).toBe("sandboxGitOffAway /p/.git{file}{error}{count}");
    expect(shown(null)).toBe("");
  });

  it("puts a path in as it is, even one holding replacement patterns", async () => {
    await withStatus({ state: "ready" });
    renderHook(() => useVmBoot({ ...chat, workspaceId: "project-10" }));
    const { container } = render(<SandboxGitNotice t={(key) => `${key} {path} end`} />);
    act(() => publishGitNotice("project-10", { ...none, planted: ["/p/$&$'$`/.git"] }));
    expect(container.textContent).toBe("sandboxGitPlanted /p/$&$'$`/.git end");
  });

  it("counts the repositories past the ones it names", async () => {
    await withStatus({ state: "ready" });
    renderHook(() => useVmBoot({ ...chat, workspaceId: "project-11" }));
    const { container } = render(<SandboxGitNotice t={withValues} />);
    act(() => publishGitNotice("project-11", { ...none, planted: ["/p/.git"], more: 2995 }));
    const lines = Array.from(screen.getByRole("status").children).map((line) => line.textContent);
    expect(lines).toEqual(["sandboxGitPlanted /p/.git{file}{error}{count}", "sandboxGitMore {path}{file}{error}2995"]);
    expect(container.textContent).not.toContain("undefined");
  });

  it("shows what a command reported only for its own project", async () => {
    await withStatus({ state: "ready" });
    renderHook(() => useVmBoot({ ...chat, workspaceId: "project-9" }));
    const { container } = render(<SandboxGitNotice t={withValues} />);
    act(() => publishGitNotice("elsewhere", { ...none, planted: ["/other/.git"] }));
    expect(container.textContent).toBe("");
    act(() => publishGitNotice("project-9", { ...none, planted: ["/p/.git"] }));
    expect(container.textContent).toContain("sandboxGitPlanted /p/.git");
  });
});

describe("the download question on a Mac", () => {
  it("names the kernel and the space the unpacked disk takes", async () => {
    vi.resetModules();
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36" });
    vi.stubGlobal("draggy", { sandbox: { status: vi.fn(async () => ({ state: "missing", bytes: 187_321_208 })) } });
    const testing = await import("@testing-library/react");
    const { refreshSandbox: refresh } = await import("../app/sandbox");
    const { SandboxNotice: Notice } = await import("../chat/SandboxNotice");
    await testing.act(async () => {
      await refresh();
    });
    testing.render(<Notice t={t} />);
    testing.fireEvent.click(testing.screen.getByRole("button", { name: "sandboxSetUp" }));
    expect(testing.screen.getByText("sandboxConfirmBodyMac")).toBeTruthy();
    expect(translations.en.sandboxConfirmBodyMac).toMatch(/kernel.*4\.6 GB/);
    testing.cleanup();
  });
});

describe("where a turn's commands run while the status loads", () => {
  const MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36";
  const WINDOWS = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36";

  // A fresh module, so the status starts out loading, with a status probe that answers only when told to.
  async function loadingOn(userAgent: string) {
    vi.resetModules();
    vi.stubGlobal("navigator", { userAgent });
    let answer: (status: SandboxStatus) => void = () => {};
    const status = vi.fn(() => new Promise<SandboxStatus>((resolve) => (answer = resolve)));
    vi.stubGlobal("draggy", { sandbox: { status } });
    const sandbox = await import("../app/sandbox");
    return { sandbox, status, answer: (next: SandboxStatus) => answer(next) };
  }
  const soon = <T,>(promise: Promise<T>) => Promise.race([promise, new Promise((resolve) => setTimeout(() => resolve("still waiting"), 50))]);

  it("on Windows does not hold a turn for the WSL probe", async () => {
    const { sandbox, status } = await loadingOn(WINDOWS);
    expect(await soon(sandbox.commandPlace(false))).toBeUndefined();
    expect(status).not.toHaveBeenCalled();
  });

  it("on a Mac waits for the status before a turn starts", async () => {
    const { sandbox, answer } = await loadingOn(MAC);
    const place = sandbox.commandPlace(false);
    expect(await soon(place)).toBe("still waiting");
    answer({ state: "macos" });
    expect(await place).toBe("mac");
  });

  it("on a Mac whose status cannot be read, offers no place to run commands, in YOLO either", async () => {
    const { sandbox } = await loadingOn(MAC);
    vi.stubGlobal("draggy", { sandbox: { status: vi.fn(async () => Promise.reject(new Error("no answer"))) } });
    expect(await sandbox.commandPlace(false)).toBeUndefined();
    expect(await sandbox.commandPlace(true)).toBeUndefined();
  });

  it.each([
    [{ state: "failed", error: "E_UNEXPECTED" }, "failed"],
    [{ state: "missing", bytes: 154_000_000 }, "notSetUp"],
  ] as const)("on Windows with the sandbox %o, every command asks first", async (failed, place) => {
    const { sandbox, answer } = await loadingOn(WINDOWS);
    const read = sandbox.refreshSandbox();
    answer(failed);
    await read;
    expect(await sandbox.commandPlace(false)).toBe(place);
  });
});

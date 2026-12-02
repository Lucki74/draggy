// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { SandboxNotice } from "../chat/SandboxNotice";
import { SandboxGroup } from "../settings/CodePages";
import { refreshSandbox, useVmBoot } from "../app/sandbox";
import type { AppSettings, SandboxStatus } from "../types";

/** The Linux sandbox VM in the renderer: the notice that names why commands ask first, the download that waits for a
 * yes, the boot when a chat opens, and the network setting. */

const t = (key: string) => key;

async function withStatus(status: SandboxStatus) {
  const api = {
    status: vi.fn(async () => status),
    install: vi.fn(async () => ({ success: true })),
    prepare: vi.fn(async (): Promise<{ success: boolean; error?: string }> => ({ success: true })),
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
    const api = await withStatus({ state: "missing", bytes: 164_000_000, network: true });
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
    await withStatus({ state: "unavailable", reason: "noKvm", network: true });
    render(<SandboxNotice t={t} yolo />);
    expect(screen.getByRole("status").textContent).toContain("sandboxFallbackYolo sandboxUnavailableNoKvm");
  });

  it("names the reason a VM cannot start and offers no download", async () => {
    await withStatus({ state: "unavailable", reason: "noKvm", network: true });
    render(<SandboxNotice t={t} />);
    expect(screen.getByRole("status").textContent).toContain("sandboxUnavailableNoKvm");
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("says nothing when the VM is ready or the system has its own sandbox", async () => {
    await withStatus({ state: "ready", network: true });
    const { container, unmount } = render(<SandboxNotice t={t} />);
    expect(container.textContent).toBe("");
    unmount();
    await withStatus({ state: "none" });
    expect(render(<SandboxNotice t={t} />).container.textContent).toBe("");
  });
});

describe("booting the VM when a chat opens", () => {
  const chat = { ready: true, runsCommands: true, workspaceId: "project-7", chatId: "chat-1", chatFolder: false, network: false };

  it("boots it for a chat that can run commands, with the network as set", async () => {
    const api = await withStatus({ state: "ready", network: true });
    const { rerender } = renderHook((props) => useVmBoot(props), { initialProps: chat });
    expect(api.prepare).toHaveBeenLastCalledWith("project-7", { chatId: "chat-1", chatFolder: false, vmNetwork: false });
    rerender({ ...chat, network: true });
    expect(api.prepare).toHaveBeenLastCalledWith("project-7", { chatId: "chat-1", chatFolder: false, vmNetwork: true });
  });

  it("shows why a VM that is set up did not boot, until a boot works", async () => {
    const api = await withStatus({ state: "ready", network: true });
    api.prepare.mockResolvedValueOnce({ success: false, error: "the VM did not start: out of memory" });
    render(<SandboxNotice t={t} />);
    renderHook(() => useVmBoot(chat));
    expect((await screen.findByRole("status")).textContent).toBe("sandboxBootFailed the VM did not start: out of memory");
    renderHook(() => useVmBoot({ ...chat, chatId: "chat-2" }));
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
  });

  it("leaves it alone when it is not set up or the chat runs no commands", async () => {
    const api = await withStatus({ state: "missing", bytes: 1, network: true });
    renderHook(() => useVmBoot({ ...chat, ready: false }));
    renderHook(() => useVmBoot({ ...chat, runsCommands: false }));
    expect(api.prepare).not.toHaveBeenCalled();
  });
});

describe("the network setting", () => {
  it("can be turned on when passt is installed", async () => {
    await withStatus({ state: "ready", network: true });
    const onUpdate = vi.fn();
    render(<SandboxGroup settings={{} as AppSettings} onUpdate={onUpdate} t={t} />);
    const toggle = screen.getByRole("switch", { name: "sandboxNetwork" });
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    fireEvent.click(toggle);
    expect(onUpdate).toHaveBeenCalledWith({ sandboxNetwork: true });
  });

  it("is greyed out with the reason when passt is missing", async () => {
    await withStatus({ state: "ready", network: false });
    render(<SandboxGroup settings={{ sandboxNetwork: true } as AppSettings} onUpdate={vi.fn()} t={t} />);
    const toggle = screen.getByRole("switch", { name: "sandboxNetwork" }) as HTMLButtonElement;
    expect(toggle.disabled).toBe(true);
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    expect(screen.getByText("sandboxNetworkNoPasst")).toBeTruthy();
  });

  it("is not shown where the system has its own sandbox", async () => {
    await withStatus({ state: "none" });
    expect(render(<SandboxGroup settings={{} as AppSettings} onUpdate={vi.fn()} t={t} />).container.textContent).toBe("");
  });
});

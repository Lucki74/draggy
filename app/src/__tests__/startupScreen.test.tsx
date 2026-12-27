// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";
import StartupScreen from "../StartupScreen";
import { translations } from "../translations";

/** The engine is set up by the app itself, so a missing one is repaired rather than reported. */

const t = (key: string) => translations.en[key] || key;

const model = {
  name: "tiny.gguf",
  filename: "tiny.gguf",
  size: 1,
  path: "tiny.gguf",
  architecture: "llama",
  contextLength: 2048,
  blockCount: 1,
  fileType: 1,
};

/** The bridge, with the engine present only once setup has run when `installs` says so. */
function installBridge({ present, installs }: { present: boolean; installs: boolean }) {
  let hasBinary = present;
  const setupEngine = vi.fn(async () => {
    if (installs) hasBinary = true;
    return { success: installs };
  });
  const status = vi.fn(async () => ({ hasBinary, ready: hasBinary, runnerType: "vulkan" }));

  (window as unknown as { draggy: unknown }).draggy = {
    gguf: {
      status,
      setupEngine,
      listModels: async () => [model],
      onProgress: () => () => {},
    },
    onDownloadProgress: () => () => {},
  };
  return { setupEngine, status };
}

/** Shows the screen and moves the clock past the pause that leaves its last status up. */
async function renderPastPause(modelName: string, onReady: (model: string) => void) {
  vi.useFakeTimers();
  render(<StartupScreen modelName={modelName} language="en" onReady={onReady} />);
  await act(() => vi.advanceTimersByTimeAsync(700));
}

beforeEach(() => {
  vi.spyOn(console, "error").mockImplementation(() => {});
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("StartupScreen engine setup", () => {
  it("installs a missing engine and carries on without an error", async () => {
    const { setupEngine, status } = installBridge({ present: false, installs: true });
    const onReady = vi.fn();
    await renderPastPause("tiny.gguf", onReady);

    expect(onReady).toHaveBeenCalledWith("tiny.gguf");
    expect(setupEngine).toHaveBeenCalledTimes(1);
    expect(status).toHaveBeenCalledTimes(2);
    expect(screen.queryByText(t("missingGgufEngine"))).toBeNull();
  });

  it("does not run setup when the engine is already there", async () => {
    const { setupEngine } = installBridge({ present: true, installs: false });
    const onReady = vi.fn();
    await renderPastPause("tiny.gguf", onReady);

    expect(onReady).toHaveBeenCalled();
    expect(setupEngine).not.toHaveBeenCalled();
  });

  it("shows the error only when setup leaves the engine missing", async () => {
    const { setupEngine } = installBridge({ present: false, installs: false });
    const onReady = vi.fn();
    render(<StartupScreen modelName="tiny.gguf" language="en" onReady={onReady} />);

    expect(await screen.findByText(t("missingGgufEngine"))).toBeTruthy();
    expect(setupEngine).toHaveBeenCalledTimes(1);
    expect(onReady).not.toHaveBeenCalled();
  });
});

/** A machine with the engine but no model, a 12 GB card, and a way to reach Hugging Face. */
function installFreshMachine(resolved: { url: string; filename: string; size: number } | null) {
  const resolveModelUrl = vi.fn(async () => resolved);
  const downloadModel = vi.fn(async () => ({ success: true }));
  (window as unknown as { draggy: unknown }).draggy = {
    getSystemSpecs: async () => ({ vram: 12, ram: 64, platform: "win32", arch: "x64", cpu: "AMD" }),
    checkInternet: async () => true,
    checkDiskSpace: async () => 500,
    resolveModelUrl,
    gguf: {
      status: async () => ({ hasBinary: true, ready: true, runnerType: "cuda" }),
      listModels: async () => [],
      onProgress: () => () => {},
      downloadModel,
    },
    onDownloadProgress: () => () => {},
  };
  return { resolveModelUrl, downloadModel };
}

describe("StartupScreen first-run model", () => {
  it("downloads the model sized to the card by its repository, then opens it by its file", async () => {
    const { resolveModelUrl, downloadModel } = installFreshMachine({
      url: "https://huggingface.co/x/resolve/main/m.gguf",
      filename: "NemoChonk-Nano-95B-A7B-Preview-UD-Q4_K_XL.gguf",
      size: 8_240_000_000,
    });
    const onReady = vi.fn();
    await renderPastPause("", onReady);

    expect(onReady).toHaveBeenCalled();
    expect(resolveModelUrl).toHaveBeenCalledWith("unsloth/NemoChonk-Nano-95B-A7B-Preview-GGUF:UD-Q4_K_XL");
    expect(downloadModel).toHaveBeenCalledWith({
      url: "https://huggingface.co/x/resolve/main/m.gguf",
      filename: "NemoChonk-Nano-95B-A7B-Preview-UD-Q4_K_XL.gguf",
      cid: expect.any(String),
    });
    expect(onReady).toHaveBeenCalledWith("NemoChonk-Nano-95B-A7B-Preview-UD-Q4_K_XL.gguf");
  });

  it("says the download failed when the model cannot be found, and starts nothing", async () => {
    const { downloadModel } = installFreshMachine(null);
    const onReady = vi.fn();
    render(<StartupScreen modelName="" language="en" onReady={onReady} />);

    expect(await screen.findByText(/Download failed/, {}, { timeout: 4000 })).toBeTruthy();
    expect(downloadModel).not.toHaveBeenCalled();
    expect(onReady).not.toHaveBeenCalled();
  });
});

describe("StartupScreen failure", () => {
  it("says what failed and offers retry, quit and the log folder", async () => {
    installBridge({ present: false, installs: false });
    render(<StartupScreen modelName="tiny.gguf" language="en" onReady={() => {}} />);

    expect(await screen.findByText(t("startupFailed"))).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toBe(t("missingGgufEngine"));
    for (const key of ["retry", "quit", "openLogFolder"]) {
      expect(screen.getByRole("button", { name: t(key) })).toBeTruthy();
    }
  });
});

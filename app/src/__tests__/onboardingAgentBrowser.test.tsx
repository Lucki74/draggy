// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import type { AppSettings, BrowserDriverProgress } from "../types";

/** The setup's Agent browser step: only where Chrome for Testing has a build and is missing, and nothing
 * downloads until the user presses Download. */

const en = (key: string) => translations.en[key];

const SETUP = {
  version: "159.0.8154.59",
  bytes: 208_943_154,
  diskBytes: 432_614_026,
  platform: "linux64",
  sha256: "90a5",
  folder: "/home/me/.local/share/draggy/browser/chrome-for-testing",
};
const READY = { state: "ready", engine: "chrome-for-testing", version: "159.0.8154.59" };

let status: Record<string, unknown>;
let finishInstall: (result: { success: boolean; error?: string }) => void;
let sendProgress: ((progress: BrowserDriverProgress) => void) | null;
let sendStatus: ((status: unknown) => void) | null = null;
let driver: Record<string, ReturnType<typeof vi.fn>>;

function machine() {
  return {
    getSystemSpecs: vi.fn(async () => ({ cpu: "AMD", ram: 64, vram: 12, gpu: "NVIDIA GeForce RTX 4070", platform: "linux", arch: "x64" })),
    checkDiskSpace: vi.fn(async () => 500),
    checkInternet: vi.fn(async () => true),
    resolveModelUrl: vi.fn(async (reference: string) => {
      const filename = `${reference.split("/")[1].split(":")[0]}.gguf`;
      return { url: `https://huggingface.co/x/${filename}`, filename, size: 8e9 };
    }),
    searchModels: vi.fn(async () => ({ success: true, models: [] })),
    modelSize: vi.fn(async () => ({ success: false })),
    onDownloadProgress: () => () => {},
    gguf: {
      status: vi.fn(async () => ({ hasBinary: true, ready: true, modelsDir: "/models" })),
      setupEngine: vi.fn(async () => ({ success: true })),
      listModels: vi.fn(async () => []),
      onProgress: () => () => {},
      downloadModel: vi.fn(() => new Promise(() => {})),
      cancelDownload: vi.fn(async () => ({ success: true })),
      deleteModel: vi.fn(async () => true),
    },
    onboarding: { start: vi.fn(async () => ({ success: true, record: null })), complete: vi.fn(async () => ({ success: true })) },
    browserDriver: driver,
  };
}

beforeEach(() => {
  vi.resetModules();
  localStorage.setItem("draggy_settings", "{}");
  status = { state: "missing", ...SETUP };
  sendProgress = null;
  driver = {
    status: vi.fn(async () => status),
    install: vi.fn(
      () =>
        new Promise((resolve) => {
          finishInstall = resolve;
        }),
    ),
    cancel: vi.fn(async () => ({ success: true })),
    remove: vi.fn(async () => ({ success: true })),
    onProgress: vi.fn((callback: typeof sendProgress) => {
      sendProgress = callback;
      return () => {
        sendProgress = null;
      };
    }),
    onStatus: vi.fn((callback: typeof sendStatus) => {
      sendStatus = callback;
      return () => {};
    }),
  };
  (window as unknown as { draggy: unknown }).draggy = machine();
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  localStorage.clear();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

/** A fresh driver store and setup for each test, so no test inherits another's install or status. */
async function renderSetup() {
  const { default: Onboarding } = await import("../onboarding/Onboarding");
  const { useFirstDownload } = await import("../onboarding/useFirstDownload");
  function Harness() {
    const [settings, setSettings] = useState<AppSettings>(defaultSettings);
    const download = useFirstDownload(window.draggy);
    return (
      <Onboarding
        settings={settings}
        onUpdateSettings={(patch) => setSettings((previous) => ({ ...previous, ...patch }))}
        download={download}
        onFinish={() => {}}
      />
    );
  }
  render(<Harness />);
}

const continueButton = () => screen.getByRole("button", { name: en("onbContinue") }) as HTMLButtonElement;
const download = () => screen.getByRole("button", { name: en("browserSetupEnable").replace("{size}", "209") });

async function toPreferences() {
  await renderSetup();
  for (const title of ["onbAppearanceTitle", "onbSourceTitle", "onbModelTitle"]) {
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en(title) });
  }
  await waitFor(() => expect(continueButton().disabled).toBe(false));
  fireEvent.click(continueButton());
  await screen.findByRole("heading", { name: en("onbPrefsTitle") });
}

async function toBrowserStep() {
  await toPreferences();
  fireEvent.click(continueButton());
  await screen.findByRole("heading", { name: en("browserSetupTitle") });
}

describe("the Agent browser step", () => {
  it("comes after Preferences where Chrome for Testing has a build, states its facts, and downloads nothing", async () => {
    await toBrowserStep();
    expect(screen.getAllByRole("listitem").map((item) => item.textContent)).toContain(
      `SHA-256 verified · Official Google build 159.0.8154.59, pinned in Draggy. A 209 MB download that unpacks to about 433 MB`,
    );
    expect(screen.getByRole("button", { name: en("browserSetupNotNow") })).toBeTruthy();
    expect(continueButton().disabled).toBe(false);
    // It sits in Extras with Preferences, so the sidebar's sections are unchanged.
    expect(screen.getByRole("listitem", { current: "step" }).textContent).toBe(en("onbNavExtras"));
    expect(driver.install).not.toHaveBeenCalled();
  });

  it("leaves focus off Download, so Enter cannot start it", async () => {
    await toBrowserStep();
    continueButton().focus();
    await act(async () => new Promise((resolve) => setTimeout(resolve, 300)));
    expect(document.activeElement).toBe(continueButton());
    expect(driver.install).not.toHaveBeenCalled();
  });

  it("goes on after Not now, or Continue, with nothing downloaded, and Back returns to it", async () => {
    await toBrowserStep();
    fireEvent.click(screen.getByRole("button", { name: en("browserSetupNotNow") }));
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    fireEvent.click(screen.getByRole("button", { name: en("onbBack") }));
    await screen.findByRole("heading", { name: en("browserSetupTitle") });
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    fireEvent.click(screen.getByRole("button", { name: en("onbBack") }));
    fireEvent.click(screen.getByRole("button", { name: en("onbBack") }));
    await screen.findByRole("heading", { name: en("onbPrefsTitle") });
    expect(driver.install).not.toHaveBeenCalled();
  });

  it("shows the download's progress, and lets the setup go on while it runs", async () => {
    await toBrowserStep();
    await act(async () => fireEvent.click(download()));
    expect(driver.install).toHaveBeenCalledTimes(1);
    act(() => sendProgress?.({ phase: "download", received: 40, total: 100 }));
    expect(screen.getByText(en("agentBrowserDownloading").replace("{percent}", "40"))).toBeTruthy();
    expect(continueButton().disabled).toBe(false);

    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    expect(driver.cancel).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: en("onbBack") }));
    await screen.findByRole("heading", { name: en("browserSetupTitle") });
    expect(screen.getByText(en("agentBrowserDownloading").replace("{percent}", "40"))).toBeTruthy();

    status = READY;
    await act(async () => finishInstall({ success: true }));
    expect(screen.getByRole("heading", { name: en("browserSetupTitle") })).toBeTruthy();
    expect(screen.getByText(en("browserSetupDone"))).toBeTruthy();
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    expect(driver.install).toHaveBeenCalledTimes(1);
  });

  it("says in the step why the agent browser cannot run when the status changes to no sandbox there", async () => {
    await toBrowserStep();
    status = { state: "unavailable", reason: "sandbox", cause: "usernsOff", installed: false };
    act(() => sendStatus?.(status as never));
    expect(screen.getByRole("heading", { name: en("agentBrowserNoSandboxTitle") })).toBeTruthy();
    expect(screen.getByText(en("agentBrowserNoSandboxUsernsOff"))).toBeTruthy();
    expect(screen.queryByRole("button", { name: en("browserSetupEnable").replace("{size}", "209") })).toBeNull();
    expect(continueButton().disabled).toBe(false);
  });

  it("says why a download failed, in the step", async () => {
    await toBrowserStep();
    await act(async () => fireEvent.click(download()));
    await act(async () => finishInstall({ success: false, error: "offline" }));
    expect(screen.getByRole("alert").textContent).toBe(en("agentBrowserOffline"));
    expect(continueButton().disabled).toBe(false);
  });

  it.each([
    ["Windows, which drives WebView2", { state: "ready", engine: "webview2", version: null }],
    ["a computer with no build, such as an Intel Mac or Linux on ARM", { state: "unavailable", reason: "arch" }],
    ["a computer where Chrome for Testing is already installed", READY],
    ["Linux where Chrome's sandbox cannot start", { state: "unavailable", reason: "sandbox", cause: "appArmor", installed: false }],
  ])("is not shown on %s", async (_, answer) => {
    status = answer;
    await toPreferences();
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    expect(screen.queryByText(en("browserSetupTitle"))).toBeNull();
    expect(driver.install).not.toHaveBeenCalled();
  });
});

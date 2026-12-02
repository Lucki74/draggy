// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import Onboarding, { type SetupOutcome } from "../onboarding/Onboarding";
import { useFirstDownload } from "../onboarding/useFirstDownload";
import App from "../App";
import { GeneralPage } from "../settings/GeneralPages";
import { installFakeDraggyApi } from "./helpers/draggyApi";
import { THEME_PALETTES } from "../onboarding/palettes";
import { defaultSettings } from "../app/settings";
import { refreshSandbox } from "../app/sandbox";
import { translations } from "../translations";
import type { AppSettings, Language } from "../types";

const en = (key: string) => translations.en[key];
const fr = (key: string) => translations.fr[key];

/** A new machine: a 12 GB card, the engine installed, nothing downloaded, each transfer held open. */
function freshMachine({ online = true, installed = [] as string[] } = {}) {
  const pending = new Map<string, (result: { success: boolean }) => void>();
  const order: string[] = [];
  const api = {
    getSystemSpecs: vi.fn(async () => ({ cpu: "AMD", ram: 64, vram: 12, gpu: "NVIDIA GeForce RTX 4070", platform: "win32", arch: "x64" })),
    checkDiskSpace: vi.fn(async () => 500),
    checkInternet: vi.fn(async () => online),
    resolveModelUrl: vi.fn(async (reference: string) => {
      const filename = `${reference.split("/")[1].split(":")[0]}.gguf`;
      return { url: `https://huggingface.co/x/${filename}`, filename, size: 8e9 };
    }),
    searchModels: vi.fn(async () => ({ success: true, models: [] })),
    modelSize: vi.fn(async () => ({ success: false })),
    onDownloadProgress: () => () => {},
    quitApp: vi.fn(),
    gguf: {
      status: vi.fn(async () => ({ hasBinary: true, ready: true, modelsDir: "C:\\Draggy\\models" })),
      setupEngine: vi.fn(async () => ({ success: true })),
      listModels: vi.fn(async () =>
        installed.map((filename) => ({ name: filename, filename, size: 1, path: filename, architecture: "llama", contextLength: 1, blockCount: 1, fileType: 1, capabilities: ["completion"] })),
      ),
      onProgress: () => () => {},
      downloadModel: vi.fn(({ filename }: { filename: string }) => {
        order.push(`download ${filename}`);
        return new Promise<{ success: boolean }>((resolve) => pending.set(filename, resolve));
      }),
      cancelDownload: vi.fn(async (filename: string) => {
        order.push(`cancel ${filename}`);
        pending.get(filename)?.({ success: false });
        return { success: true };
      }),
      deleteModel: vi.fn(async () => true),
    },
    onboarding: {
      start: vi.fn(async () => ({ success: true, record: null })),
      complete: vi.fn(async (setupPath: string) => ({ success: true, record: { version: 1, status: "done", path: setupPath } })),
    },
  };
  (window as unknown as { draggy: unknown }).draggy = api;
  return { api, order, finish: (filename: string) => pending.get(filename)?.({ success: true }) };
}

function Harness({
  language = "en",
  onFinish,
  onSettings,
}: {
  language?: Language;
  onFinish: (model: string, outcome: SetupOutcome) => void;
  onSettings?: (settings: AppSettings) => void;
}) {
  const [settings, setSettings] = useState<AppSettings>({
    ...defaultSettings,
    ...(language ? { language } : {}),
  });
  const download = useFirstDownload(window.draggy);
  onSettings?.(settings);
  return (
    <Onboarding
      settings={settings}
      onUpdateSettings={(patch) => setSettings((previous) => ({ ...previous, ...patch }))}
      download={download}
      onFinish={onFinish}
    />
  );
}

const continueButton = (t = en) => screen.getByRole("button", { name: t("onbContinue") }) as HTMLButtonElement;

async function toLocalStep(t = en) {
  fireEvent.click(continueButton(t));
  await screen.findByRole("heading", { name: t("onbAppearanceTitle") });
  fireEvent.click(continueButton(t));
  await screen.findByRole("heading", { name: t("onbSourceTitle") });
  fireEvent.click(continueButton(t));
  await screen.findByRole("heading", { name: t("onbModelTitle") });
}

beforeEach(() => {
  localStorage.setItem("draggy_settings", "{}");
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("the setup's screens", () => {
  it("walks welcome, appearance and the model in English, each allowed on only when it may be", async () => {
    const { api } = freshMachine();
    render(<Harness onFinish={() => {}} />);

    expect(await screen.findByRole("heading", { name: en("onbWelcomeTitle") })).toBeTruthy();
    expect(continueButton().disabled).toBe(false);
    expect(api.onboarding.start).toHaveBeenCalled();

    await toLocalStep();
    expect(await screen.findByText(/NVIDIA GeForce RTX 4070/)).toBeTruthy();
    expect(screen.getByText(en("onbRecommended"))).toBeTruthy();
    await waitFor(() => expect(continueButton().disabled).toBe(false));
  });

  it("speaks French throughout when French is chosen", async () => {
    freshMachine();
    render(<Harness language="fr" onFinish={() => {}} />);

    expect(await screen.findByRole("heading", { name: fr("onbWelcomeTitle") })).toBeTruthy();
    await toLocalStep(fr);
    expect(await screen.findByText(fr("onbRecommended"))).toBeTruthy();
    expect(screen.getByRole("button", { name: fr("onbSkip") })).toBeTruthy();
  });

  it("keeps the model step closed offline, and says why", async () => {
    freshMachine({ online: false });
    render(<Harness onFinish={() => {}} />);
    await toLocalStep();

    expect(await screen.findByText(en("onbOffline"))).toBeTruthy();
    expect(continueButton().disabled).toBe(true);
  });
});

describe("nothing downloads before the user chooses", () => {
  it("starts neither the engine nor a model until Continue on the model step", async () => {
    const { api } = freshMachine();
    render(<Harness onFinish={() => {}} />);
    await toLocalStep();
    await waitFor(() => expect(continueButton().disabled).toBe(false));
    await new Promise((resolve) => setTimeout(resolve, 50));

    expect(api.gguf.downloadModel).not.toHaveBeenCalled();
    expect(api.gguf.setupEngine).not.toHaveBeenCalled();
    expect(api.resolveModelUrl).not.toHaveBeenCalled();

    fireEvent.click(continueButton());
    await waitFor(() => expect(api.gguf.downloadModel).toHaveBeenCalledTimes(1));
  });

  it("cancels the first download before starting a different choice", async () => {
    const { order } = freshMachine();
    render(<Harness onFinish={() => {}} />);
    await toLocalStep();
    await waitFor(() => expect(continueButton().disabled).toBe(false));
    fireEvent.click(continueButton());
    await waitFor(() => expect(order).toContain("download gpt-oss-20b-GGUF.gguf"));

    fireEvent.click(screen.getByRole("button", { name: en("onbBack") }));
    await screen.findByRole("heading", { name: en("onbModelTitle") });
    fireEvent.click(await screen.findByRole("radio", { name: new RegExp(en("onbLighter")) }));
    fireEvent.click(continueButton());
    const isSecond = (entry: string) => entry.startsWith("download") && !entry.includes("gpt-oss-20b");
    await waitFor(() => expect(order.some(isSecond)).toBe(true));

    const cancelled = order.indexOf("cancel gpt-oss-20b-GGUF.gguf");
    expect(cancelled).toBeGreaterThan(-1);
    expect(cancelled).toBeLessThan(order.findIndex(isSecond));
  });
});

describe("finishing", () => {
  it("opens Start once the download is under way, leaving the record to the app", async () => {
    const { api } = freshMachine();
    const onFinish = vi.fn();
    render(<Harness onFinish={onFinish} />);
    await toLocalStep();
    await waitFor(() => expect(continueButton().disabled).toBe(false));
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbPrefsTitle") });
    fireEvent.click(continueButton());

    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    const start = screen.getByRole("button", { name: en("onbStart") }) as HTMLButtonElement;
    await waitFor(() => expect(api.gguf.downloadModel).toHaveBeenCalled());
    await waitFor(() => expect(start.disabled).toBe(false));
    expect(screen.getByText(en("onbReadyWaiting"))).toBeTruthy();

    fireEvent.click(start);
    await waitFor(() =>
      expect(onFinish).toHaveBeenCalledWith("gpt-oss-20b-GGUF.gguf", expect.objectContaining({ path: "local" })),
    );
    // Written by the app once the model is on disk, or a quit now would skip the setup next time.
    expect(api.onboarding.complete).not.toHaveBeenCalled();
  });

  it("closes on Skip with no model, no dialog and no download", async () => {
    const { api } = freshMachine({ installed: ["have.gguf"] });
    const onFinish = vi.fn();
    render(<Harness onFinish={onFinish} />);
    await screen.findByRole("heading", { name: en("onbWelcomeTitle") });

    fireEvent.click(screen.getByRole("button", { name: en("onbSkip") }));
    expect(screen.queryByRole("dialog")).toBeNull();
    await waitFor(() => expect(onFinish).toHaveBeenCalledWith("", expect.objectContaining({ path: "skipped" })));
    expect(api.onboarding.complete).toHaveBeenCalledWith("skipped");
    expect(api.gguf.downloadModel).not.toHaveBeenCalled();
  });
});

describe("the appearance cards", () => {
  it("draw each theme in the colours of src/index.css", () => {
    const css = fs.readFileSync(path.join(__dirname, "..", "index.css"), "utf8");
    const light = css.slice(css.indexOf(":root"), css.indexOf("body.dark"));
    const dark = css.slice(css.indexOf("body.dark"), css.indexOf("@layer"));
    const tokens = {
      canvas: "--surface-canvas",
      base: "--surface-base",
      raised: "--surface-raised",
      rule: "--rule",
      ruleControl: "--rule-control",
      primary: "--text-primary",
      tertiary: "--text-tertiary",
    };
    for (const [key, token] of Object.entries(tokens)) {
      expect(light, token).toContain(`${token}: ${THEME_PALETTES.light[key as keyof typeof tokens]};`);
      expect(dark, token).toContain(`${token}: ${THEME_PALETTES.dark[key as keyof typeof tokens]};`);
    }
  });
});

describe("from the setup into the app", () => {
  it("lands in the app on Start, and a reload would no longer open the setup", async () => {
    installFakeDraggyApi();
    const fake = window.draggy as unknown as Record<string, unknown>;
    const machine = freshMachine();
    const parts = machine.api as unknown as Record<string, unknown>;
    for (const key of Object.keys(parts)) fake[key] = parts[key];
    (window as unknown as { draggy: unknown }).draggy = fake;
    window.history.pushState(null, "", "/?onboarding=true");

    render(<App />);
    await screen.findByRole("heading", { name: en("onbWelcomeTitle") });
    await toLocalStep();
    await waitFor(() => expect(continueButton().disabled).toBe(false));
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbPrefsTitle") });
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    await waitFor(() => expect(machine.api.gguf.downloadModel).toHaveBeenCalled());
    machine.finish("gpt-oss-20b-GGUF.gguf");
    const start = screen.getByRole("button", { name: en("onbStart") }) as HTMLButtonElement;
    await waitFor(() => expect(start.disabled).toBe(false));
    fireEvent.click(start);

    expect(await screen.findByRole("button", { name: "Settings" })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: en("onbReadyTitle") })).toBeNull();
    expect(window.location.search).toBe("");
    expect(machine.api.onboarding.complete).toHaveBeenCalledWith("local");
  });
});

describe("running the setup again", () => {
  it("asks first, then has main reopen the setup", async () => {
    const fake = installFakeDraggyApi();
    render(<GeneralPage settings={defaultSettings} onUpdate={() => {}} t={en} />);

    fireEvent.click(screen.getByRole("button", { name: en("onbRunAgainButton") }));
    const dialog = await screen.findByRole("dialog");
    expect(fake.resets).toBe(0);
    fireEvent.click(within(dialog).getByRole("button", { name: en("onbRunAgainConfirm") }));
    await waitFor(() => expect(fake.resets).toBe(1));
  });
});

describe("the preferences step", () => {
  async function toPreferences() {
    await toLocalStep();
    await waitFor(() => expect(continueButton().disabled).toBe(false));
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbPrefsTitle") });
  }

  it("writes each preference where the app reads it", async () => {
    freshMachine();
    let latest = defaultSettings;
    render(<Harness onFinish={() => {}} onSettings={(settings) => (latest = settings)} />);
    await toPreferences();

    expect(screen.queryByRole("radiogroup", { name: en("onbPermissionTitle") })).toBeNull();
    fireEvent.click(screen.getByRole("radio", { name: en("codeMode") }));
    expect(localStorage.getItem("draggy_mode")).toBe("code");
    const permissions = screen.getByRole("radiogroup", { name: en("onbPermissionTitle") });
    fireEvent.click(within(permissions).getAllByRole("radio")[0]);
    expect(latest.codePermissionMode).not.toBe("acceptEdits");

    fireEvent.click(screen.getByRole("button", { name: en("onbMore") }));
    fireEvent.click(screen.getByRole("switch", { name: en("showMetrics") }));
    expect(latest.showMetrics).toBe(true);
    expect(latest.metricsChosen).toBe(true);
    fireEvent.click(screen.getAllByRole("radio", { name: en("effortHigh") })[0]);
    expect(latest.effort).toBe("high");
  });

  it("says what the speed and memory switch shows", async () => {
    freshMachine();
    render(<Harness onFinish={() => {}} />);
    await toPreferences();
    fireEvent.click(screen.getByRole("button", { name: en("onbMore") }));
    expect(screen.getByText(en("showMetricsHint"))).toBeTruthy();
  });

  /** Windows without WSL: the sandbox's status and its two setup calls. */
  function withoutWsl(api: object) {
    const sandbox = {
      status: vi.fn(async () => ({ state: "needsWsl", reason: "noWsl", bytes: 154_000_000 })),
      install: vi.fn(async () => ({ success: true })),
      installWsl: vi.fn(async () => ({ success: true })),
    };
    Object.assign(api, { sandbox });
    return sandbox;
  }

  afterEach(async () => {
    // The sandbox's status is shared by the whole renderer, so the next test starts from none again.
    (window as unknown as { draggy: object }).draggy = { sandbox: { status: async () => ({ state: "none" }) } };
    await refreshSandbox();
  });

  it("offers the sandbox on Windows without WSL and installs it on Continue only while ticked", async () => {
    const { api } = freshMachine();
    const sandbox = withoutWsl(api);
    const { unmount } = render(<Harness onFinish={() => {}} />);
    await toPreferences();
    const box = (await screen.findByRole("checkbox", { name: en("onbExtraSandbox") })) as HTMLInputElement;
    expect(box.checked).toBe(true);
    fireEvent.click(box);
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    expect(sandbox.installWsl).not.toHaveBeenCalled();
    unmount();

    const ticked = withoutWsl(freshMachine().api);
    render(<Harness onFinish={() => {}} />);
    await toPreferences();
    await screen.findByRole("checkbox", { name: en("onbExtraSandbox") });
    fireEvent.click(continueButton());
    await waitFor(() => expect(ticked.installWsl).toHaveBeenCalledTimes(1));
    expect(ticked.install).not.toHaveBeenCalled();
  });

  it("queues a ticked extra behind the model", async () => {
    const { api, order, finish } = freshMachine();
    const onFinish = vi.fn();
    render(<Harness onFinish={onFinish} />);
    await toPreferences();

    fireEvent.click(screen.getByRole("checkbox", { name: en("onbExtraVoice") }));
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    await waitFor(() => expect(api.gguf.downloadModel).toHaveBeenCalled());
    expect(order.filter((entry) => entry.startsWith("download"))).toEqual(["download gpt-oss-20b-GGUF.gguf"]);

    finish("gpt-oss-20b-GGUF.gguf");
    // A 12 GB card gets Gemma 4 12B for voice.
    await waitFor(() => expect(order).toContain("download gemma-4-12b-it-GGUF.gguf"));
  });

  it("queues the image model the card and RAM can carry, into the image folder", async () => {
    const { api, order, finish } = freshMachine();
    Object.assign(api, {
      sd: {
        status: vi.fn(async () => ({ models: [] })),
        onProgress: vi.fn(() => () => {}),
        cancelDownload: vi.fn(async () => true),
        downloadRepo: vi.fn(async (reference: string) => {
          order.push(`image ${reference}`);
          return { success: true };
        }),
      },
    });
    render(<Harness onFinish={() => {}} />);
    await toPreferences();

    fireEvent.click(screen.getByRole("checkbox", { name: en("onbExtraImage") }));
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    await waitFor(() => expect(order).toContain("download gpt-oss-20b-GGUF.gguf"));
    expect(order.some((entry) => entry.startsWith("image"))).toBe(false);

    finish("gpt-oss-20b-GGUF.gguf");
    // A 12 GB card with 64 GB of RAM holds Qwen-Image 2.1 at Q8.
    await waitFor(() => expect(order).toContain("image unsloth/Qwen-Image-2.1-GGUF:Q8_0"));
  });
});

describe("an extra still downloading at Start", () => {
  it("is taken on by the app's own downloads", async () => {
    installFakeDraggyApi();
    const fake = window.draggy as unknown as Record<string, unknown>;
    const machine = freshMachine();
    const parts = machine.api as unknown as Record<string, unknown>;
    for (const key of Object.keys(parts)) fake[key] = parts[key];
    (window as unknown as { draggy: unknown }).draggy = fake;
    window.history.pushState(null, "", "/?onboarding=true");

    render(<App />);
    await screen.findByRole("heading", { name: en("onbWelcomeTitle") });
    await toLocalStep();
    await waitFor(() => expect(continueButton().disabled).toBe(false));
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbPrefsTitle") });
    fireEvent.click(screen.getByRole("checkbox", { name: en("onbExtraVoice") }));
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    await waitFor(() => expect(machine.api.gguf.downloadModel).toHaveBeenCalled());
    machine.finish("gpt-oss-20b-GGUF.gguf");
    await waitFor(() => expect(machine.order).toContain("download gemma-4-12b-it-GGUF.gguf"));

    fireEvent.click(screen.getByRole("button", { name: en("onbStart") }));
    expect(await screen.findByRole("button", { name: "Settings" })).toBeTruthy();
    // Asked for again by the model manager, which the main process joins to the transfer under way.
    await waitFor(() =>
      expect(machine.order.filter((entry) => entry === "download gemma-4-12b-it-GGUF.gguf")).toHaveLength(2),
    );
  });
});

/** The whole app on a new install, with the fake main process standing in for the real one. */
function freshApp() {
  installFakeDraggyApi();
  const fake = window.draggy as unknown as Record<string, unknown>;
  const machine = freshMachine();
  const parts = machine.api as unknown as Record<string, unknown>;
  for (const key of Object.keys(parts)) fake[key] = parts[key];
  (window as unknown as { draggy: unknown }).draggy = fake;
  window.history.pushState(null, "", "/?onboarding=true");
  render(<App />);
  return machine;
}

async function toReady() {
  await screen.findByRole("heading", { name: en("onbWelcomeTitle") });
  await toLocalStep();
  await waitFor(() => expect(continueButton().disabled).toBe(false));
  fireEvent.click(continueButton());
  await screen.findByRole("heading", { name: en("onbPrefsTitle") });
  fireEvent.click(continueButton());
  await screen.findByRole("heading", { name: en("onbReadyTitle") });
}

describe("entering the app while the model downloads", () => {
  it("shows the download, holds the first message, and sends it once the model lands", async () => {
    const machine = freshApp();
    await toReady();
    await waitFor(() => expect(machine.api.gguf.downloadModel).toHaveBeenCalled());
    const start = screen.getByRole("button", { name: en("onbStart") }) as HTMLButtonElement;
    await waitFor(() => expect(start.disabled).toBe(false));
    fireEvent.click(start);

    const composer = (await screen.findByPlaceholderText(en("onbStillDownloading"))) as HTMLTextAreaElement;
    expect(screen.getByText("gpt-oss-20b-GGUF.gguf", { selector: "[aria-live] *" })).toBeTruthy();
    fireEvent.change(composer, { target: { value: "Hello" } });
    const send = composer.closest("form")!.querySelector("button[type=submit]") as HTMLButtonElement;
    expect(send.disabled).toBe(true);
    expect(machine.api.onboarding.complete).not.toHaveBeenCalled();

    machine.finish("gpt-oss-20b-GGUF.gguf");
    await waitFor(() => expect(screen.queryByPlaceholderText(en("onbStillDownloading"))).toBeNull());
    expect(screen.queryByText("gpt-oss-20b-GGUF.gguf", { selector: "[aria-live] *" })).toBeNull();
    expect((composer.closest("form")!.querySelector("button[type=submit]") as HTMLButtonElement).disabled).toBe(false);
    await waitFor(() => expect(machine.api.onboarding.complete).toHaveBeenCalledWith("local"));
  });

  it("puts a suggested prompt in the composer, not sent", async () => {
    const machine = freshApp();
    await toReady();
    await waitFor(() => expect(machine.api.gguf.downloadModel).toHaveBeenCalled());
    machine.finish("gpt-oss-20b-GGUF.gguf");
    const chip = screen.getByRole("button", { name: en("onbPrompt2") }) as HTMLButtonElement;
    await waitFor(() => expect(chip.disabled).toBe(false));
    fireEvent.click(chip);

    const composer = (await screen.findByRole("textbox")) as HTMLTextAreaElement;
    await waitFor(() => expect(composer.value).toBe(en("onbPrompt2")));
    expect(localStorage.getItem("draggy_mode")).toBe("chat");
    expect(screen.queryByText(en("onbPrompt2"), { selector: ".markdown-body *" })).toBeNull();
  });
});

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
import { translations } from "../translations";
import { formatBytes } from "../formatBytes";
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

/** What Talk fetches on first use for English without WebGPU (jsdom has none), byte sizes from Hugging Face. */
const VOICE_FILES: Record<string, number> = {
  "draggy://models/onnx-community/moonshine-base-ONNX/resolve/main/config.json": 922,
  "draggy://models/onnx-community/moonshine-base-ONNX/resolve/main/generation_config.json": 147,
  "draggy://models/onnx-community/moonshine-base-ONNX/resolve/main/preprocessor_config.json": 128,
  "draggy://models/onnx-community/moonshine-base-ONNX/resolve/main/tokenizer.json": 3761754,
  "draggy://models/onnx-community/moonshine-base-ONNX/resolve/main/tokenizer_config.json": 135735,
  "draggy://models/onnx-community/moonshine-base-ONNX/resolve/main/onnx/encoder_model_quantized.onnx": 20513063,
  "draggy://models/onnx-community/moonshine-base-ONNX/resolve/main/onnx/decoder_model_merged_quantized.onnx": 42498870,
  "draggy://models/Supertone/supertonic-3/resolve/main/onnx/tts.json": 8253,
  "draggy://models/Supertone/supertonic-3/resolve/main/onnx/unicode_indexer.json": 277676,
  "draggy://models/Supertone/supertonic-3/resolve/main/onnx/duration_predictor.onnx": 3700147,
  "draggy://models/Supertone/supertonic-3/resolve/main/onnx/text_encoder.onnx": 36416150,
  "draggy://models/Supertone/supertonic-3/resolve/main/onnx/vector_estimator.onnx": 256534781,
  "draggy://models/Supertone/supertonic-3/resolve/main/onnx/vocoder.onnx": 101424195,
  "draggy://models/Supertone/supertonic-3/resolve/main/voice_styles/F1.json": 292046,
};
/** The same for French, which Whisper Base hears. */
const FRENCH_VOICE_FILES: Record<string, number> = {
  "draggy://models/onnx-community/whisper-base/resolve/main/config.json": 2243,
  "draggy://models/onnx-community/whisper-base/resolve/main/generation_config.json": 3832,
  "draggy://models/onnx-community/whisper-base/resolve/main/preprocessor_config.json": 339,
  "draggy://models/onnx-community/whisper-base/resolve/main/tokenizer.json": 2480466,
  "draggy://models/onnx-community/whisper-base/resolve/main/tokenizer_config.json": 282682,
  "draggy://models/onnx-community/whisper-base/resolve/main/onnx/encoder_model_quantized.onnx": 23201314,
  "draggy://models/onnx-community/whisper-base/resolve/main/onnx/decoder_model_merged_quantized.onnx": 53693315,
  ...Object.fromEntries(Object.entries(VOICE_FILES).filter(([url]) => url.includes("supertonic"))),
};
const VOICE_BYTES = Object.values(VOICE_FILES).reduce((sum, bytes) => sum + bytes, 0);

/** Records each URL fetched; with `hold`, every answer waits for release(). */
function stubVoiceFetch({ hold = false } = {}) {
  const fetched = Object.assign([] as string[], { release: () => {} });
  let open: Promise<void> = Promise.resolve();
  if (hold) open = new Promise((resolve) => (fetched.release = resolve));
  vi.stubGlobal("fetch", async (url: string) => {
    fetched.push(String(url));
    await open;
    return new Response(new Uint8Array(1));
  });
  return fetched;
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
  vi.unstubAllGlobals();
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
    await waitFor(() => expect(order).toContain("download NemoChonk-Nano-95B-A7B-Preview-GGUF.gguf"));

    fireEvent.click(screen.getByRole("button", { name: en("onbBack") }));
    await screen.findByRole("heading", { name: en("onbModelTitle") });
    fireEvent.click(await screen.findByRole("radio", { name: new RegExp(en("onbLighter")) }));
    fireEvent.click(continueButton());
    const isSecond = (entry: string) => entry.startsWith("download") && !entry.includes("NemoChonk-Nano-95B");
    await waitFor(() => expect(order.some(isSecond)).toBe(true));

    const cancelled = order.indexOf("cancel NemoChonk-Nano-95B-A7B-Preview-GGUF.gguf");
    expect(cancelled).toBeGreaterThan(-1);
    expect(cancelled).toBeLessThan(order.findIndex(isSecond));
  });
});

describe("finishing", () => {
  it("opens Draggy only once the model is on disk, leaving the record to the app", async () => {
    const { api, finish } = freshMachine();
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
    expect(start.disabled).toBe(true);
    finish("NemoChonk-Nano-95B-A7B-Preview-GGUF.gguf");
    await waitFor(() => expect(start.disabled).toBe(false));
    expect(screen.getByText(en("onbInstallDone"))).toBeTruthy();

    fireEvent.click(start);
    await waitFor(() =>
      expect(onFinish).toHaveBeenCalledWith("NemoChonk-Nano-95B-A7B-Preview-GGUF.gguf", expect.objectContaining({ path: "local" })),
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
    machine.finish("NemoChonk-Nano-95B-A7B-Preview-GGUF.gguf");
    const start = screen.getByRole("button", { name: en("onbStart") }) as HTMLButtonElement;
    await waitFor(() => expect(start.disabled).toBe(false));
    fireEvent.click(start);

    expect(await screen.findByRole("button", { name: "Settings" })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: en("onbReadyTitle") })).toBeNull();
    expect(window.location.search).toBe("");
    expect(machine.api.onboarding.complete).toHaveBeenCalledWith("local");
  });

  it("opens the app with no model on the launch after Skip", async () => {
    installFakeDraggyApi();
    window.history.pushState(null, "", "/");

    render(<App />);

    expect(await screen.findByRole("button", { name: "Settings" })).toBeTruthy();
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

    fireEvent.click(screen.getByRole("switch", { name: en("showMetrics") }));
    expect(latest.showMetrics).toBe(true);
    expect(latest.metricsChosen).toBe(true);
    fireEvent.click(screen.getAllByRole("radio", { name: en("effortHigh") })[0]);
    expect(latest).toMatchObject({ defaultEffort: "high", effort: "high", codeDefaultEffort: "high", codeEffort: "high" });
  });

  it("shows the speed and memory switch and thinking without a More button", async () => {
    freshMachine();
    render(<Harness onFinish={() => {}} />);
    await toPreferences();
    expect(screen.queryByRole("button", { name: "More" })).toBeNull();
    expect(screen.getByRole("switch", { name: en("showMetrics") })).toBeTruthy();
    expect(screen.getByText(en("showMetricsHint"))).toBeTruthy();
    const thinking = screen.getByRole("radiogroup", { name: en("effort") });
    expect(within(thinking).getByRole("radio", { name: en("effortAuto") }).getAttribute("aria-checked")).toBe("true");
  });

  it("queues the speech recognizer and the Supertonic voice behind the model, and no chat model", async () => {
    const { api, order, finish } = freshMachine();
    const fetched = stubVoiceFetch();
    render(<Harness onFinish={() => {}} />);
    await toPreferences();

    // The row's size is what the download below fetches.
    const row = screen.getByText(en("onbExtraVoice"), { selector: "label" }).parentElement!;
    expect(row.textContent).toContain(formatBytes(VOICE_BYTES, "en"));

    fireEvent.click(screen.getByRole("checkbox", { name: en("onbExtraVoice") }));
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    await waitFor(() => expect(api.gguf.downloadModel).toHaveBeenCalled());
    expect(fetched).toHaveLength(0);

    finish("NemoChonk-Nano-95B-A7B-Preview-GGUF.gguf");
    await waitFor(() => expect([...fetched].sort()).toEqual(Object.keys(VOICE_FILES).sort()));
    expect(order.filter((entry) => entry.startsWith("download"))).toEqual(["download NemoChonk-Nano-95B-A7B-Preview-GGUF.gguf"]);
  });

  it("downloads the recognizer the row names after the language changes", async () => {
    const { finish } = freshMachine();
    const fetched = stubVoiceFetch();
    render(<Harness onFinish={() => {}} />);
    await toPreferences();
    fireEvent.click(screen.getByRole("checkbox", { name: en("onbExtraVoice") }));
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });

    for (let step = 0; step < 4; step++) fireEvent.click(screen.getByRole("button", { name: en("onbBack") }));
    await screen.findByRole("heading", { name: en("onbAppearanceTitle") });
    fireEvent.click(screen.getByRole("combobox", { name: en("language") }));
    fireEvent.click(screen.getByRole("option", { name: "Français" }));
    for (const heading of ["onbSourceTitle", "onbModelTitle", "onbPrefsTitle", "onbReadyTitle"]) {
      await waitFor(() => expect(continueButton(fr).disabled).toBe(false));
      fireEvent.click(continueButton(fr));
      await screen.findByRole("heading", { name: fr(heading) });
    }

    finish("NemoChonk-Nano-95B-A7B-Preview-GGUF.gguf");
    await waitFor(() => expect([...fetched].sort()).toEqual(Object.keys(FRENCH_VOICE_FILES).sort()));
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
    await waitFor(() => expect(order).toContain("download NemoChonk-Nano-95B-A7B-Preview-GGUF.gguf"));
    expect(order.some((entry) => entry.startsWith("image"))).toBe(false);

    finish("NemoChonk-Nano-95B-A7B-Preview-GGUF.gguf");
    // A 12 GB card with 64 GB of RAM holds ERNIE-Image Turbo at Q8.
    await waitFor(() => expect(order).toContain("image unsloth/ERNIE-Image-Turbo-GGUF:Q8_0"));
  });

  it("offers no image model where the image engine needs a newer macOS, and says which", async () => {
    const { api } = freshMachine();
    Object.assign(api, {
      sd: { status: vi.fn(async () => ({ models: [], needsMacos: 15 })), onProgress: vi.fn(() => () => {}) },
    });
    render(<Harness onFinish={() => {}} />);
    await toPreferences();

    expect(screen.getByText("Making images on this Mac needs macOS 15 or newer. Image models from a provider work.")).toBeTruthy();
    const box = screen.getByRole("checkbox", { name: en("onbExtraImage") }) as HTMLInputElement;
    expect(box.disabled || box.getAttribute("aria-disabled") === "true").toBe(true);
  });
});

/** The whole app on a new install, with the fake main process standing in for the real one. */
function freshApp(sandbox?: Record<string, unknown>) {
  installFakeDraggyApi();
  const fake = window.draggy as unknown as Record<string, unknown>;
  const machine = freshMachine();
  const parts = machine.api as unknown as Record<string, unknown>;
  for (const key of Object.keys(parts)) fake[key] = parts[key];
  if (sandbox) fake.sandbox = sandbox;
  (window as unknown as { draggy: unknown }).draggy = fake;
  window.history.pushState(null, "", "/?onboarding=true");
  render(<App />);
  return machine;
}

async function toPreferencesInApp() {
  await screen.findByRole("heading", { name: en("onbWelcomeTitle") });
  await toLocalStep();
  await waitFor(() => expect(continueButton().disabled).toBe(false));
  fireEvent.click(continueButton());
  await screen.findByRole("heading", { name: en("onbPrefsTitle") });
}

describe("an extra on the install step", () => {
  it("holds Open Draggy until it has downloaded", async () => {
    const machine = freshApp();
    await toPreferencesInApp();
    const fetched = stubVoiceFetch({ hold: true });
    fireEvent.click(screen.getByRole("checkbox", { name: en("onbExtraVoice") }));
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    await waitFor(() => expect(machine.api.gguf.downloadModel).toHaveBeenCalled());
    machine.finish("NemoChonk-Nano-95B-A7B-Preview-GGUF.gguf");
    await waitFor(() => expect(fetched).toHaveLength(1));
    const start = screen.getByRole("button", { name: en("onbStart") }) as HTMLButtonElement;
    expect(start.disabled).toBe(true);

    fetched.release();
    await waitFor(() => expect([...fetched].sort()).toEqual(Object.keys(VOICE_FILES).sort()));
    await waitFor(() => expect(start.disabled).toBe(false));
    fireEvent.click(start);
    expect(await screen.findByRole("button", { name: "Settings" })).toBeTruthy();
    // The model manager is never asked for a chat model beside the one chosen.
    expect(machine.order.filter((entry) => entry.startsWith("download"))).toEqual(["download NemoChonk-Nano-95B-A7B-Preview-GGUF.gguf"]);
  });

  it("carries on with the extras when the model download fails and its part is skipped", async () => {
    const machine = freshApp();
    const fetched = stubVoiceFetch();
    await toPreferencesInApp();
    fireEvent.click(screen.getByRole("checkbox", { name: en("onbExtraVoice") }));
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    await waitFor(() => expect(machine.api.gguf.downloadModel).toHaveBeenCalled());

    // The model transfer fails; the extras queued behind it must not stall forever.
    await machine.api.gguf.cancelDownload("NemoChonk-Nano-95B-A7B-Preview-GGUF.gguf");
    expect(await screen.findByRole("button", { name: en("retry") })).toBeTruthy();
    await waitFor(() => expect([...fetched].sort()).toEqual(Object.keys(VOICE_FILES).sort()));

    // The failed model is the last part left: skipping it opens the app with no model.
    const start = screen.getByRole("button", { name: en("onbStart") }) as HTMLButtonElement;
    expect(start.disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: en("onbSkipPart") }));
    await waitFor(() => expect(start.disabled).toBe(false));
    fireEvent.click(start);
    expect(await screen.findByRole("button", { name: "Settings" })).toBeTruthy();
    expect(machine.api.onboarding.complete).toHaveBeenCalledWith("skipped");
  });
});

describe("the command sandbox", () => {
  it("installs on its own when switched on, and Open Draggy waits for it", async () => {
    let installed = false;
    let release: () => void = () => {};
    const sandbox = {
      image: async () => null,
      status: vi.fn(async () => (installed ? { state: "ready" } : { state: "missing", bytes: 1e9 })),
      install: vi.fn(() => new Promise((resolve) => (release = () => resolve({ success: true })))),
    };
    const machine = freshApp(sandbox);
    await toPreferencesInApp();
    expect((screen.getByRole("switch", { name: en("onbExtraSandbox") }) as HTMLButtonElement).getAttribute("aria-checked")).toBe("true");
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    await waitFor(() => expect(sandbox.install).toHaveBeenCalled());
    machine.finish("NemoChonk-Nano-95B-A7B-Preview-GGUF.gguf");
    const start = screen.getByRole("button", { name: en("onbStart") }) as HTMLButtonElement;
    await waitFor(() => expect(screen.getAllByRole("img", { name: en("onbPartReady") }).length).toBeGreaterThan(0));
    expect(start.disabled).toBe(true);

    installed = true;
    release();
    await waitFor(() => expect(start.disabled).toBe(false));
  });

  it("shows no switch where this computer cannot run it", async () => {
    const sandbox = { image: async () => null, status: vi.fn(async () => ({ state: "unavailable", reason: "arch" })), install: vi.fn() };
    freshApp(sandbox);
    await toPreferencesInApp();
    expect(screen.queryByRole("switch", { name: en("onbExtraSandbox") })).toBeNull();
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    expect(sandbox.install).not.toHaveBeenCalled();
  });

  it("offers Retry and Skip when its setup fails", async () => {
    const sandbox = {
      image: async () => null,
      status: vi.fn(async () => ({ state: "missing", bytes: 1e9 })),
      install: vi.fn(async () => ({ success: false, error: "disk full" })),
    };
    const machine = freshApp(sandbox);
    await toPreferencesInApp();
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    machine.finish("NemoChonk-Nano-95B-A7B-Preview-GGUF.gguf");
    const start = screen.getByRole("button", { name: en("onbStart") }) as HTMLButtonElement;
    expect(await screen.findByText("Disk full")).toBeTruthy();
    expect(screen.getByRole("button", { name: en("retry") })).toBeTruthy();
    expect(start.disabled).toBe(true);

    fireEvent.click(screen.getByRole("button", { name: en("onbSkipPart") }));
    await waitFor(() => expect(start.disabled).toBe(false));
  });
});

describe("choosing where models are stored", () => {
  function twoDrives({ locked = false, chosen = false } = {}) {
    const machine = freshMachine();
    const state = {
      current: "C:\\Draggy\\models",
      chosen,
      locked,
      candidates: [
        { path: "C:\\Draggy\\models", speed: "ssd", system: true, external: false, freeBytes: 100e9, recommended: false },
        { path: "D:\\Draggy\\models", speed: "nvme", system: false, external: false, freeBytes: 900e9, recommended: true },
      ],
    };
    const set = vi.fn(async (folder: string) => {
      state.current = folder;
      state.chosen = true;
      return { success: true };
    });
    Object.assign(machine.api, {
      modelLocation: {
        state: vi.fn(async () => ({ ...state })),
        set,
        pick: vi.fn(async () => ({ success: true, path: "E:\\Draggy\\models" })),
      },
    });
    return { ...machine, set };
  }
  const drive = (letter: string) => screen.findByRole("radio", { name: new RegExp(`^${letter}:`) });

  it("takes the recommended drive when nothing was chosen, and lets another or a folder replace it", async () => {
    const { set } = twoDrives();
    render(<Harness onFinish={() => {}} />);
    await toLocalStep();

    expect((await drive("D")).getAttribute("aria-checked")).toBe("true");
    expect(set).toHaveBeenCalledWith("D:\\Draggy\\models");

    fireEvent.click(await drive("C"));
    await waitFor(() => expect(set).toHaveBeenLastCalledWith("C:\\Draggy\\models"));

    fireEvent.click(screen.getByRole("button", { name: en("onbStoreBrowse") }));
    await waitFor(() => expect(set).toHaveBeenLastCalledWith("E:\\Draggy\\models"));
    expect((await drive("E")).getAttribute("aria-checked")).toBe("true");
  });

  it("keeps a folder the user already chose", async () => {
    const { set } = twoDrives({ chosen: true });
    render(<Harness onFinish={() => {}} />);
    await toLocalStep();

    expect((await drive("C")).getAttribute("aria-checked")).toBe("true");
    expect(set).not.toHaveBeenCalled();
  });

  it("only shows the folder once models are in it", async () => {
    const { set } = twoDrives({ locked: true });
    render(<Harness onFinish={() => {}} />);
    await toLocalStep();

    expect(await screen.findByText(en("onbStoreLocked"))).toBeTruthy();
    expect(screen.getByText("C:\\Draggy\\models")).toBeTruthy();
    expect(screen.queryByRole("button", { name: en("onbStoreBrowse") })).toBeNull();
    expect(set).not.toHaveBeenCalled();
  });
});

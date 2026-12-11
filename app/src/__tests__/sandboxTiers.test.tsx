// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import Onboarding from "../onboarding/Onboarding";
import Preferences, { type SandboxChoice } from "../onboarding/steps/Preferences";
import { useFirstDownload } from "../onboarding/useFirstDownload";
import { SandboxGroup } from "../settings/CodePages";
import { ensureSandbox, refreshSandbox, sandboxTools, useSandbox } from "../app/sandbox";
import { buildSystemPrompt, vmToolsPrompt } from "../prompts";
import { registerCommandTools } from "../tools/commands";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import { formatBytes } from "../formatBytes";
import type { AppSettings, SandboxStatus, SandboxTierId, SandboxTierInfo } from "../types";
import type { ToolEnvironment } from "../tools/registry";

/** The sandbox's tiers of pre-loaded tools: what core reports, how Setup and Settings pick one, and what the model is
 * told. Standard and Full are not published until the maintainer pins them, and a pick of one is refused. */

const en = (key: string) => translations.en[key];
const MINIMAL = ["ca-certificates", "git", "build-essential", "python3", "nodejs", "npm"];
const STANDARD = [...MINIMAL, "pandoc", "ffmpeg", "python3-pandas"];
const FULL = [...STANDARD, "libreoffice-writer-nogui"];

function tiers(published: SandboxTierId[] = ["minimal"]): SandboxTierInfo[] {
  const sizes = { minimal: 154_469_567, standard: 512_000_000, full: 1_300_000_000 };
  const packages = { minimal: MINIMAL, standard: STANDARD, full: FULL };
  return (["minimal", "standard", "full"] as const).map((id) => ({
    id,
    packages: packages[id],
    downloadBytes: published.includes(id) ? sizes[id] : null,
    pinned: published.includes(id),
  }));
}

/** A main process whose saved tier and installed tier follow the calls, as core's do. */
function fakeSandbox({ published = ["minimal"] as SandboxTierId[], installed = null as SandboxTierId | null, chosen = "minimal" as SandboxTierId } = {}) {
  const machine = { installed, chosen, calls: [] as string[], failure: null as string | null };
  const listed = tiers(published);
  const status = async (): Promise<SandboxStatus> => {
    const ready = machine.installed === machine.chosen;
    const size = listed.find((tier) => tier.id === machine.chosen)?.downloadBytes ?? 0;
    const base = { selectedTier: machine.chosen, tier: ready ? machine.chosen : null, tiers: listed };
    return ready ? { state: "ready", ...base } : { state: "missing", bytes: size, ...base };
  };
  const api = {
    image: async () => null,
    status: vi.fn(status),
    setTier: vi.fn(async (tier: SandboxTierId) => {
      machine.calls.push(`setTier ${tier}`);
      if (!published.includes(tier)) return { success: false, error: `The ${tier} sandbox is not published yet for this computer, so nothing was downloaded.` };
      machine.chosen = tier;
      return { success: true };
    }),
    // With a tier, core saves it only once its image is in place, as a switch of a set-up sandbox does.
    install: vi.fn(async (tier?: SandboxTierId) => {
      const target = tier ?? machine.chosen;
      machine.calls.push(`install ${target}`);
      if (machine.failure) return { success: false, error: machine.failure };
      machine.installed = target;
      machine.chosen = target;
      return { success: true };
    }),
    installWsl: vi.fn(async () => ({ success: true })),
    prepare: vi.fn(async () => ({ success: true })),
    gitNotice: vi.fn(async () => null),
  };
  return { api, machine };
}

async function withSandbox(sandbox: ReturnType<typeof fakeSandbox>) {
  vi.stubGlobal("draggy", { sandbox: sandbox.api });
  await act(async () => {
    await refreshSandbox();
  });
  return sandbox;
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  localStorage.clear();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("the sandbox store", () => {
  it("saves the tier before the download, so the download is the tier picked", async () => {
    const sandbox = await withSandbox(fakeSandbox({ published: ["minimal", "standard"], chosen: "standard" }));
    await act(async () => {
      await ensureSandbox(false, "minimal");
    });
    expect(sandbox.machine.calls).toEqual(["setTier minimal", "install minimal"]);
  });

  it("downloads nothing when a tier that is not published is picked, and says why", async () => {
    const sandbox = await withSandbox(fakeSandbox());
    function Failure() {
      return <p>{useSandbox().failure}</p>;
    }
    const { container } = render(<Failure />);
    await act(async () => {
      await ensureSandbox(false, "full");
    });
    expect(sandbox.machine.calls).toEqual(["setTier full"]);
    expect(sandbox.api.install).not.toHaveBeenCalled();
    expect(container.textContent).toContain("not published yet");
  });

  it("does not save a tier that is already the chosen one", async () => {
    const sandbox = await withSandbox(fakeSandbox());
    await act(async () => {
      await ensureSandbox(false, "minimal");
    });
    expect(sandbox.machine.calls).toEqual(["install minimal"]);
  });

  it("names the booted tier's tools only once the VM is ready", () => {
    const listed = tiers(["minimal", "standard"]);
    expect(sandboxTools({ state: "ready", tier: "standard", selectedTier: "standard", tiers: listed })).toEqual(STANDARD);
    expect(sandboxTools({ state: "missing", bytes: 1, tier: null, selectedTier: "standard", tiers: listed })).toBeUndefined();
    expect(sandboxTools({ state: "ready" })).toBeUndefined();
    expect(sandboxTools({ state: "macos" })).toBeUndefined();
  });
});

describe("the tools line in the prompt", () => {
  beforeAll(registerCommandTools);
  const settings = { effort: "medium", webMode: "on", customInstructions: [] } as unknown as AppSettings;
  const mode = { nativeTools: true, nativeThinking: false };
  const environment: ToolEnvironment = { canRunCommands: true, webMode: "on", codeExecution: false, libraryReady: false, hasFolder: true, projectRoot: "/p", commandSandbox: "vm" };
  const prompt = (patch: Partial<ToolEnvironment>) => buildSystemPrompt(settings, mode, { ...environment, ...patch });

  it("names every pre-loaded package when commands run in the VM", () => {
    expect(prompt({ sandboxTools: STANDARD })).toContain(vmToolsPrompt(STANDARD));
    expect(vmToolsPrompt(["git", "ffmpeg"])).toBe("Pre-installed in the VM (Debian package names): git, ffmpeg.");
  });

  it("names the Node every tier ships from the pin, which no tier's package list holds", () => {
    const pin = JSON.parse(fs.readFileSync(path.resolve(import.meta.dirname, "../../scripts/sandbox-image-pin.json"), "utf8"));
    const major = /^v(\d+)\./.exec(pin.node.version)?.[1];
    expect(prompt({})).toContain(`Node ${major} with npm and npx works there`);
  });

  it("says nothing of tools when commands do not run in the VM or the tier is unknown", () => {
    expect(prompt({ commandSandbox: "notSetUp", sandboxTools: STANDARD })).not.toContain("Pre-installed in the VM");
    expect(prompt({})).not.toContain("Pre-installed in the VM");
  });
});

function PreferencesHarness({ sandbox }: { sandbox: SandboxChoice | null }) {
  const [settings, setSettings] = useState<AppSettings>(defaultSettings);
  return (
    <Preferences
      settings={settings}
      onUpdateSettings={(patch) => setSettings((previous) => ({ ...previous, ...patch }))}
      mode="chat"
      onMode={() => {}}
      offers={{ voice: null, library: null, image: null }}
      chosen={{ voice: false, library: false, image: false }}
      onExtra={() => {}}
      sandbox={sandbox}
      language="en"
      t={en}
    />
  );
}

const choice = (patch: Partial<SandboxChoice> = {}): SandboxChoice => ({
  on: true,
  onChange: vi.fn(),
  tier: "minimal",
  tiers: tiers(),
  onTier: vi.fn(),
  ...patch,
});

function openTiers() {
  if (!screen.queryByRole("listbox", { name: en("sandboxTier") })) fireEvent.click(screen.getByRole("button", { name: en("sandboxTier") }));
  return within(screen.getByRole("listbox", { name: en("sandboxTier") }));
}

describe("the tier on Setup's preferences", () => {
  it("sits under the sandbox switch with each published tier's size and what it pre-loads", () => {
    render(<PreferencesHarness sandbox={choice({ tiers: tiers(["minimal", "standard"]), tier: "standard" })} />);
    const row = screen.getByRole("button", { name: en("sandboxTier") });
    expect(row.textContent).toContain(en("sandboxTierStandard"));
    expect(screen.getByText(`${en("sandboxTierStandardHint")} Download: ${formatBytes(512_000_000, "en")}.`)).toBeTruthy();
    const list = openTiers();
    expect(list.getByRole("option", { name: new RegExp(`${en("sandboxTierMinimal")}.*${formatBytes(154_469_567, "en")}`) })).toBeTruthy();
    const full = list.getByRole("option", { name: new RegExp(`${en("sandboxTierFull")}.*${en("sandboxTierNotPublished")}`) }) as HTMLButtonElement;
    expect(full.disabled).toBe(true);
  });

  it("cannot pick a tier that is not published, and picks a published one", () => {
    const sandbox = choice({ tiers: tiers(["minimal", "standard"]) });
    render(<PreferencesHarness sandbox={sandbox} />);
    fireEvent.click(openTiers().getByRole("option", { name: new RegExp(en("sandboxTierFull")) }));
    expect(sandbox.onTier).not.toHaveBeenCalled();
    fireEvent.click(openTiers().getByRole("option", { name: new RegExp(en("sandboxTierStandard")) }));
    expect(sandbox.onTier).toHaveBeenCalledWith("standard");
  });

  it("is hidden with the sandbox off, and with no sandbox at all, as on an Intel Mac", () => {
    const { unmount } = render(<PreferencesHarness sandbox={choice({ on: false })} />);
    expect(screen.getByRole("switch", { name: en("onbExtraSandbox") })).toBeTruthy();
    expect(screen.queryByRole("button", { name: en("sandboxTier") })).toBeNull();
    unmount();
    render(<PreferencesHarness sandbox={null} />);
    expect(screen.queryByRole("switch", { name: en("onbExtraSandbox") })).toBeNull();
    expect(screen.queryByRole("button", { name: en("sandboxTier") })).toBeNull();
  });
});

/** Enough of a new machine to reach the preferences step with no model to download. */
function setupMachine(sandbox: ReturnType<typeof fakeSandbox>) {
  window.draggy = {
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
    onboarding: {
      start: vi.fn(async () => ({ success: true, record: null })),
      complete: vi.fn(async () => ({ success: true, record: null })),
    },
    sandbox: sandbox.api,
  } as unknown as Window["draggy"];
}

function SetupHarness() {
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

const continueButton = () => screen.getByRole("button", { name: en("onbContinue") }) as HTMLButtonElement;

async function toPreferences() {
  render(<SetupHarness />);
  await screen.findByRole("heading", { name: en("onbWelcomeTitle") });
  fireEvent.click(continueButton());
  await screen.findByRole("heading", { name: en("onbAppearanceTitle") });
  fireEvent.click(continueButton());
  await screen.findByRole("heading", { name: en("onbSourceTitle") });
  fireEvent.click(continueButton());
  await screen.findByRole("heading", { name: en("onbModelTitle") });
  await waitFor(() => expect(continueButton().disabled).toBe(false));
  fireEvent.click(continueButton());
  await screen.findByRole("heading", { name: en("onbPrefsTitle") });
}

describe("the tier through Setup", () => {
  beforeEach(() => {
    localStorage.setItem("draggy_settings", "{}");
  });

  it("preselects the tier core chose, Standard once published, and downloads the one picked after Continue", async () => {
    const sandbox = fakeSandbox({ published: ["minimal", "standard"], chosen: "standard" });
    setupMachine(sandbox);
    await toPreferences();
    expect(screen.getByRole("button", { name: en("sandboxTier") }).textContent).toContain(en("sandboxTierStandard"));
    fireEvent.click(openTiers().getByRole("option", { name: new RegExp(en("sandboxTierMinimal")) }));
    expect(sandbox.api.setTier).not.toHaveBeenCalled();

    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    await waitFor(() => expect(sandbox.machine.calls).toEqual(["setTier minimal", "install minimal"]));
  });

  it("keeps Minimal while it is the only tier published", async () => {
    const sandbox = fakeSandbox();
    setupMachine(sandbox);
    await toPreferences();
    expect(screen.getByRole("button", { name: en("sandboxTier") }).textContent).toContain(en("sandboxTierMinimal"));
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    await waitFor(() => expect(sandbox.machine.calls).toEqual(["install minimal"]));
  });

  it("downloads nothing when the sandbox is switched off", async () => {
    const sandbox = fakeSandbox({ published: ["minimal", "standard"], chosen: "standard" });
    setupMachine(sandbox);
    await toPreferences();
    fireEvent.click(screen.getByRole("switch", { name: en("onbExtraSandbox") }));
    expect(screen.queryByRole("button", { name: en("sandboxTier") })).toBeNull();
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbReadyTitle") });
    expect(sandbox.machine.calls).toEqual([]);
  });
});

describe("the tier in Settings", () => {
  const renderGroup = () => render(<SandboxGroup settings={{ language: "en" } as AppSettings} onUpdate={vi.fn()} t={en} />);

  it("switches a set-up sandbox only after a yes, then downloads the new tier", async () => {
    const sandbox = await withSandbox(fakeSandbox({ published: ["minimal", "standard"], installed: "minimal" }));
    renderGroup();
    fireEvent.click(openTiers().getByRole("option", { name: new RegExp(en("sandboxTierStandard")) }));
    const dialog = screen.getByRole("dialog");
    expect(dialog.textContent).toContain(formatBytes(512_000_000, "en"));
    expect(sandbox.machine.calls).toEqual([]);
    await act(async () => {
      fireEvent.click(within(dialog).getByRole("button", { name: en("sandboxConfirmDownload") }));
    });
    await waitFor(() => expect(sandbox.machine.calls).toEqual(["install standard"]));
    await waitFor(() => expect(screen.getByRole("button", { name: en("sandboxTier") }).textContent).toContain(en("sandboxTierStandard")));
  });

  it("keeps the set-up tier running when the switch's download fails", async () => {
    const sandbox = await withSandbox(fakeSandbox({ published: ["minimal", "standard"], installed: "minimal" }));
    sandbox.machine.failure = "disk full";
    renderGroup();
    fireEvent.click(openTiers().getByRole("option", { name: new RegExp(en("sandboxTierStandard")) }));
    await act(async () => {
      fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: en("sandboxConfirmDownload") }));
    });
    await waitFor(() => expect(screen.getByText(new RegExp("disk full"))).toBeTruthy());
    expect(sandbox.machine.calls).toEqual(["install standard"]);
    expect(sandbox.api.setTier).not.toHaveBeenCalled();
    expect(await sandbox.api.status()).toMatchObject({ state: "ready", tier: "minimal", selectedTier: "minimal" });
    expect(screen.getByRole("button", { name: en("sandboxTier") }).textContent).toContain(en("sandboxTierMinimal"));

    sandbox.machine.failure = null;
    fireEvent.click(openTiers().getByRole("option", { name: new RegExp(en("sandboxTierStandard")) }));
    await act(async () => {
      fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: en("sandboxConfirmDownload") }));
    });
    await waitFor(() => expect(screen.queryByText(new RegExp("disk full"))).toBeNull());
    expect(sandbox.machine.calls).toEqual(["install standard", "install standard"]);
  });

  it("keeps the tier when the switch is cancelled", async () => {
    const sandbox = await withSandbox(fakeSandbox({ published: ["minimal", "standard"], installed: "minimal" }));
    renderGroup();
    fireEvent.click(openTiers().getByRole("option", { name: new RegExp(en("sandboxTierStandard")) }));
    const cancel = within(screen.getByRole("dialog")).getAllByRole("button", { name: en("cancel") });
    fireEvent.click(cancel.find((button) => button.textContent === en("cancel"))!);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(sandbox.machine.calls).toEqual([]);
  });

  it("only remembers the tier of a sandbox not set up yet, which downloads after the usual yes", async () => {
    const sandbox = await withSandbox(fakeSandbox({ published: ["minimal", "standard"] }));
    renderGroup();
    const standard = openTiers().getByRole("option", { name: new RegExp(en("sandboxTierStandard")) });
    await act(async () => {
      fireEvent.click(standard);
    });
    expect(screen.queryByRole("dialog")).toBeNull();
    await waitFor(() => expect(sandbox.machine.calls).toEqual(["setTier standard"]));
  });

  it("shows the tier on an Apple silicon Mac, whose sandbox is a VM too", async () => {
    vi.stubGlobal("navigator", { ...navigator, userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15" });
    await withSandbox(fakeSandbox({ installed: "minimal" }));
    renderGroup();
    expect(screen.getByRole("button", { name: en("sandboxTier") }).textContent).toContain(en("sandboxTierMinimal"));
    expect(screen.getByText(`${en("sandboxTierMinimalHint")} Download: ${formatBytes(154_469_567, "en")}.`)).toBeTruthy();
  });

  it("is not shown on an Intel Mac, which has no sandbox", async () => {
    vi.stubGlobal("draggy", { sandbox: { status: async () => ({ state: "macos" }) } });
    await act(async () => {
      await refreshSandbox();
    });
    expect(renderGroup().container.textContent).toBe("");
  });
});

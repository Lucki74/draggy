// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import Onboarding, { type SetupOutcome } from "../onboarding/Onboarding";
import { useFirstDownload } from "../onboarding/useFirstDownload";
import App from "../App";
import { installFakeDraggyApi } from "./helpers/draggyApi";
import { defaultSettings } from "../app/settings";
import { fill } from "../onboarding/text";
import { translations } from "../translations";
import type { AccountProgress, AppSettings, ProviderCatalogEntry, ProviderInstance } from "../types";

const en = (key: string) => translations.en[key];

const openai = (patch: Partial<ProviderInstance> = {}): ProviderInstance => ({
  id: "openai",
  type: "openai",
  label: "OpenAI",
  name: "OpenAI",
  kind: "cloud",
  protocol: "openai",
  baseUrl: "https://api.openai.com/v1",
  enabled: true,
  pinnedModels: ["gpt-x"],
  promptProfile: "auto",
  modelOverrides: {},
  hasKey: true,
  keyHint: "abcd",
  needsKey: true,
  newModels: [],
  ...patch,
});

const entry = (available = true): ProviderCatalogEntry => ({
  id: "openai",
  name: "OpenAI",
  kind: "cloud",
  protocol: "openai",
  vendor: "openai",
  keyUrl: null,
  needsKey: true,
  available,
  remote: false,
  baseUrl: null,
  editableBaseUrl: false,
});

/** A new machine with the engine installed; `installed` files count as models already on disk. */
function machine({ instances = [] as ProviderInstance[], catalog = [entry()], installed = [] as string[] } = {}) {
  const api = {
    getSystemSpecs: vi.fn(async () => ({ cpu: "AMD", ram: 16, vram: 12, gpu: "GPU", platform: "win32", arch: "x64" })),
    checkDiskSpace: vi.fn(async () => 500),
    checkInternet: vi.fn(async () => true),
    resolveModelUrl: vi.fn(async (reference: string) => {
      const filename = `${reference.split("/")[1].split(":")[0]}.gguf`;
      return { url: `https://huggingface.co/x/${filename}`, filename, size: 2e9 };
    }),
    modelSize: vi.fn(async () => ({ success: false })),
    onDownloadProgress: () => () => {},
    gguf: {
      status: vi.fn(async () => ({ hasBinary: true, ready: true, modelsDir: "C:\\Draggy\\models" })),
      setupEngine: vi.fn(async () => ({ success: true })),
      listModels: vi.fn(async () =>
        installed.map((filename) => ({ name: filename, filename, size: 1, path: filename, architecture: "llama", contextLength: 1, blockCount: 1, fileType: 1, capabilities: ["completion"] })),
      ),
      onProgress: () => () => {},
      downloadModel: vi.fn(() => new Promise(() => {})),
      cancelDownload: vi.fn(async () => ({ success: true })),
    },
    onboarding: {
      start: vi.fn(async () => ({ success: true, record: null })),
      complete: vi.fn(async () => ({ success: true })),
    },
    providers: {
      list: vi.fn(async () => instances),
      catalog: vi.fn(async () => catalog),
      scan: vi.fn(async () => ({ success: true, servers: [], checked: 37 })),
      models: vi.fn(async (id: string) => ({
        success: true,
        models: [{ id: "gpt-x", ref: `@${id}/gpt-x`, contextLength: null, maxOutputTokens: null, capabilities: ["completion"], cloud: true, pinned: true, override: null }],
      })),
    },
  };
  (window as unknown as { draggy: unknown }).draggy = api;
  return api;
}

function Harness({ onFinish }: { onFinish: (model: string, outcome: SetupOutcome) => void }) {
  const [settings, setSettings] = useState<AppSettings>({ ...defaultSettings });
  const download = useFirstDownload(window.draggy);
  return (
    <Onboarding
      settings={settings}
      onUpdateSettings={(patch) => setSettings((previous) => ({ ...previous, ...patch }))}
      download={download}
      onFinish={onFinish}
    />
  );
}

const continueButton = () => screen.getByRole("button", { name: en("onbContinue") }) as HTMLButtonElement;

async function toProvider(card: "onbSourceProvider" | "onbSourceBoth") {
  await screen.findByRole("heading", { name: en("onbWelcomeTitle") });
  fireEvent.click(continueButton());
  await screen.findByRole("heading", { name: en("onbAppearanceTitle") });
  fireEvent.click(continueButton());
  await screen.findByRole("heading", { name: en("onbSourceTitle") });
  fireEvent.click(screen.getByRole("radio", { name: new RegExp(en(card)) }));
  fireEvent.click(continueButton());
  if (card === "onbSourceBoth") {
    await screen.findByRole("heading", { name: en("onbLocalTitle") });
    await waitFor(() => expect(continueButton().disabled).toBe(false));
    fireEvent.click(continueButton());
  }
  await screen.findByRole("heading", { name: en("onbProviderTitle") });
}

async function toReady() {
  await waitFor(() => expect(continueButton().disabled).toBe(false));
  fireEvent.click(continueButton());
  await screen.findByRole("heading", { name: en("onbPrefsTitle") });
  fireEvent.click(continueButton());
  await screen.findByRole("heading", { name: en("onbReadyTitle") });
}

beforeEach(() => localStorage.setItem("draggy_settings", "{}"));

afterEach(() => {
  cleanup();
  localStorage.clear();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("the provider step", () => {
  it("finishes on a provider's model alone, recorded at once, with no model downloaded", async () => {
    const api = machine({ instances: [openai()] });
    const onFinish = vi.fn();
    render(<Harness onFinish={onFinish} />);
    await toProvider("onbSourceProvider");
    await toReady();

    // No model of Draggy's own is listed, only the engine.
    expect(screen.getByText(en("onbPartEngine"))).toBeTruthy();
    const start = screen.getByRole("button", { name: en("onbStart") }) as HTMLButtonElement;
    await waitFor(() => expect(start.disabled).toBe(false));
    fireEvent.click(start);

    await waitFor(() => expect(onFinish).toHaveBeenCalledWith("@openai/gpt-x", expect.objectContaining({ path: "provider" })));
    expect(api.onboarding.complete).toHaveBeenCalledWith("provider");
    expect(api.gguf.downloadModel).not.toHaveBeenCalled();
  });

  it("says what the scan found on the step, and when a scan again fails", async () => {
    const api = machine({ instances: [openai()] });
    render(<Harness onFinish={() => {}} />);
    await toProvider("onbSourceProvider");

    expect(await screen.findByText("Looked at 37 open ports · No local servers found")).toBeTruthy();
    api.providers.scan.mockRejectedValueOnce(new Error("ipc down"));
    fireEvent.click(screen.getByRole("button", { name: en("scanServers") }));
    expect(await screen.findByText(en("scanFailed"))).toBeTruthy();
  });

  it("holds Continue until a provider is on with a model ticked", async () => {
    machine({ instances: [openai({ enabled: false })] });
    render(<Harness onFinish={() => {}} />);
    await toProvider("onbSourceProvider");

    expect(await screen.findByText(en("onbProviderPick"))).toBeTruthy();
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(continueButton().disabled).toBe(true);
  });

  it("shows keyed providers switched off, with the reason, when there is no keystore", async () => {
    machine({ instances: [openai({ enabled: false, hasKey: false, keyHint: "" })], catalog: [entry(false)] });
    render(<Harness onFinish={() => {}} />);
    await toProvider("onbSourceProvider");

    expect(await screen.findByText(en("noKeystoreProviders"))).toBeTruthy();
    const toggle = (await screen.findByRole("switch", { name: "OpenAI" })) as HTMLButtonElement;
    expect(toggle.disabled).toBe(true);
  });

  it("lists the keyed providers with no heading, and offers a custom provider first", async () => {
    const custom = { ...entry(), id: "custom", name: "Custom (OpenAI-compatible)", vendor: null, needsKey: false, editableBaseUrl: true };
    machine({ catalog: [entry(), custom] });
    render(<Harness onFinish={() => {}} />);
    await toProvider("onbSourceProvider");

    fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
    const list = (await screen.findByRole("button", { name: "OpenAI" })).closest("ul")!;
    expect(screen.queryByText(/api keys/i)).toBeNull();
    expect(within(list).getAllByRole("button").map((item) => item.textContent)).toEqual(["Custom (OpenAI-compatible)", "OpenAI"]);
  });

  it("keeps Draggy's own model as the default on both, and leaves the record to the app", async () => {
    const api = machine({ instances: [openai()], installed: ["have.gguf"] });
    const onFinish = vi.fn();
    render(<Harness onFinish={onFinish} />);
    await toProvider("onbSourceBoth");
    await toReady();

    const start = screen.getByRole("button", { name: en("onbStart") }) as HTMLButtonElement;
    await waitFor(() => expect(start.disabled).toBe(false));
    fireEvent.click(start);

    await waitFor(() => expect(onFinish).toHaveBeenCalledWith("have.gguf", expect.objectContaining({ path: "both" })));
    expect(api.onboarding.complete).not.toHaveBeenCalled();
  });
});

describe("when Draggy's own engine cannot be installed", () => {
  const withoutEngine = (options: Parameters<typeof machine>[0]) => {
    const api = machine(options);
    api.gguf.status.mockImplementation(async () => ({ hasBinary: false, ready: false, modelsDir: "" }));
    api.gguf.setupEngine.mockImplementation(async () => ({ success: false }));
    return api;
  };
  const startButton = () => screen.getByRole("button", { name: en("onbStart") }) as HTMLButtonElement;

  it("opens on a provider's model all the same, and says the engine can follow later", async () => {
    const api = withoutEngine({ instances: [openai()] });
    const onFinish = vi.fn();
    render(<Harness onFinish={onFinish} />);
    await toProvider("onbSourceProvider");
    await toReady();

    expect(await screen.findByText(en("onbEngineLater"))).toBeTruthy();
    expect(screen.getByText(en("onbInstallDoneLater"))).toBeTruthy();
    expect(screen.queryByText(en("onbInstallDone"))).toBeNull();
    // Nothing to skip, since it holds nothing up. Trying again stays possible.
    expect(screen.queryByRole("button", { name: en("onbSkipPart") })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: en("retry") }));
    await waitFor(() => expect(api.gguf.setupEngine).toHaveBeenCalledTimes(2));

    await waitFor(() => expect(startButton().disabled).toBe(false));
    fireEvent.click(startButton());
    await waitFor(() => expect(onFinish).toHaveBeenCalledWith("@openai/gpt-x", expect.objectContaining({ path: "provider" })));
  });

  it("opens on the provider's model with both chosen, since Draggy's own cannot answer yet", async () => {
    const api = withoutEngine({ instances: [openai()], installed: ["have.gguf"] });
    const onFinish = vi.fn();
    render(<Harness onFinish={onFinish} />);
    await toProvider("onbSourceBoth");
    await toReady();

    expect(await screen.findByText(en("onbEngineLater"))).toBeTruthy();
    await waitFor(() => expect(startButton().disabled).toBe(false));
    fireEvent.click(startButton());
    await waitFor(() => expect(onFinish).toHaveBeenCalledWith("@openai/gpt-x", expect.objectContaining({ path: "provider" })));
    expect(api.onboarding.complete).toHaveBeenCalledWith("provider");
  });

  it("still holds the app back when a model of Draggy's own is the only one", async () => {
    const api = withoutEngine({ installed: ["have.gguf"] });
    api.gguf.setupEngine.mockImplementation(async () => ({ success: false, cause: "refused" }));
    render(<Harness onFinish={() => {}} />);
    await screen.findByRole("heading", { name: en("onbWelcomeTitle") });
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbAppearanceTitle") });
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbSourceTitle") });
    fireEvent.click(continueButton());
    await screen.findByRole("heading", { name: en("onbModelTitle") });
    await toReady();

    expect(await screen.findByText(en("engineDownloadRefused"))).toBeTruthy();
    expect(screen.queryByText(en("onbEngineLater"))).toBeNull();
    expect(startButton().disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: en("onbSkipPart") }));
    await waitFor(() => expect(startButton().disabled).toBe(false));
  });
});

/** The whole app on a new install, the fake main process under this file's machine. */
function freshApp(options: Parameters<typeof machine>[0]) {
  installFakeDraggyApi();
  const fake = window.draggy as unknown as Record<string, unknown>;
  const api = machine(options);
  for (const [key, value] of Object.entries(api)) fake[key] = value;
  (window as unknown as { draggy: unknown }).draggy = fake;
  window.history.pushState(null, "", "/?onboarding=true");
  render(<App />);
  return api;
}

describe("from the provider step into the app", () => {
  it("opens on the provider's model, recorded as provider", async () => {
    const api = freshApp({ instances: [openai()] });
    await toProvider("onbSourceProvider");
    await toReady();
    const start = screen.getByRole("button", { name: en("onbStart") }) as HTMLButtonElement;
    await waitFor(() => expect(start.disabled).toBe(false));
    fireEvent.click(start);

    expect(await screen.findByRole("button", { name: "Settings" })).toBeTruthy();
    expect(api.onboarding.complete).toHaveBeenCalledWith("provider");
    await waitFor(() => expect(localStorage.getItem("draggy_settings")).toContain("@openai/gpt-x"));
    expect(api.onboarding.complete).not.toHaveBeenCalledWith("local");
  });

  it("records both once Draggy's own model is on disk", async () => {
    const api = freshApp({ instances: [openai()], installed: ["have.gguf"] });
    await toProvider("onbSourceBoth");
    await toReady();
    const start = screen.getByRole("button", { name: en("onbStart") }) as HTMLButtonElement;
    await waitFor(() => expect(start.disabled).toBe(false));
    fireEvent.click(start);

    await waitFor(() => expect(api.onboarding.complete).toHaveBeenCalledWith("both"));
    expect(api.onboarding.complete).not.toHaveBeenCalledWith("local");
  });
});

const chatgpt: ProviderCatalogEntry = { ...entry(), id: "chatgpt", name: "ChatGPT", kind: "account", protocol: "codex", needsKey: false, download: 52e6 };

/** A new machine whose catalog has a plan; status always reads signed out, and the sign-in waits for the test. */
function withPlan() {
  const api = machine({ catalog: [entry(), chatgpt] });
  let kept: ProviderInstance[] = [];
  let settle: (answer: unknown) => void = () => {};
  const progress = new Set<(p: AccountProgress) => void>();
  const extra = {
    list: vi.fn(async () => kept.map((item) => ({ ...item }))),
    add: vi.fn(async ({ type }: { type: string }) => {
      const added = openai({ id: type, type, label: "ChatGPT", name: "ChatGPT", kind: "account", protocol: "codex", enabled: false, pinnedModels: [], hasKey: false, needsKey: false });
      kept = [...kept, added];
      return { success: true, instance: added };
    }),
    update: vi.fn(async (id: string, patch: Partial<ProviderInstance>) => {
      kept = kept.map((item) => (item.id === id ? { ...item, ...patch } : item));
      return { success: true, instance: kept.find((item) => item.id === id) };
    }),
    accountStatus: vi.fn(async () => ({ success: true, status: { signedIn: false } })),
    accountSignIn: vi.fn(() => new Promise((resolve) => (settle = resolve))),
    accountCancel: vi.fn(async () => ({ success: true })),
    accountSignOut: vi.fn(async () => ({ success: true })),
    onAccountProgress: vi.fn((callback: (p: AccountProgress) => void) => {
      progress.add(callback);
      return () => progress.delete(callback);
    }),
  };
  Object.assign(api.providers, extra);
  return { api: api.providers as typeof api.providers & typeof extra, settle: (answer: unknown) => act(async () => settle(answer)) };
}

const signInButton = () => screen.findByRole("button", { name: fill(en("signInWith"), { name: "ChatGPT" }) });

describe("a plan on the provider step", () => {
  it("offers the plan in its own group with the size of its first sign-in, fetching nothing to show it", async () => {
    const { api } = withPlan();
    render(<Harness onFinish={() => {}} />);
    await toProvider("onbSourceProvider");

    expect(await screen.findByText(en("accountsGroup"))).toBeTruthy();
    expect(await signInButton()).toBeTruthy();
    expect(screen.getByText(fill(en("onbSourceDownload"), { size: "52 MB" }))).toBeTruthy();
    expect(api.add).not.toHaveBeenCalled();
    expect(api.accountSignIn).not.toHaveBeenCalled();
  });

  it("signs in from the tile, names who receives the conversations, and lets the step go on with the plan's model", async () => {
    const { api, settle } = withPlan();
    render(<Harness onFinish={() => {}} />);
    await toProvider("onbSourceProvider");
    fireEvent.click(await signInButton());
    await waitFor(() => expect(api.accountSignIn).toHaveBeenCalledWith("chatgpt"));
    expect(continueButton().disabled).toBe(true);

    await settle({ success: true, status: { signedIn: true, email: "me@example.com" } });
    expect(await screen.findByText(fill(en("onbAccountData"), { vendor: "OpenAI" }))).toBeTruthy();
    expect(screen.queryByText(fill(en("onbSourceDownload"), { size: "52 MB" }))).toBeNull();
    expect(api.update).toHaveBeenLastCalledWith("chatgpt", { enabled: true, pinnedModels: ["gpt-x"] });
    await waitFor(() => expect(continueButton().disabled).toBe(false));

    // The runtime is on disk now, so signing out offers the sign-in again without the size.
    fireEvent.click(screen.getByRole("button", { name: en("signOut") }));
    expect(await signInButton()).toBeTruthy();
    expect(screen.queryByText(fill(en("onbSourceDownload"), { size: "52 MB" }))).toBeNull();
  });

  it("finishes on the plan's model once signed in, recorded as provider", async () => {
    const { api, settle } = withPlan();
    const onFinish = vi.fn();
    render(<Harness onFinish={onFinish} />);
    await toProvider("onbSourceProvider");
    fireEvent.click(await signInButton());
    await waitFor(() => expect(api.accountSignIn).toHaveBeenCalled());
    await settle({ success: true, status: { signedIn: true } });
    await toReady();
    const start = screen.getByRole("button", { name: en("onbStart") }) as HTMLButtonElement;
    await waitFor(() => expect(start.disabled).toBe(false));
    fireEvent.click(start);
    await waitFor(() => expect(onFinish).toHaveBeenCalledWith("@chatgpt/gpt-x", expect.objectContaining({ path: "provider" })));
  });

  it("asks plan or key when the vendor is picked from the Add list, and the plan signs in from its tile", async () => {
    const { api } = withPlan();
    render(<Harness onFinish={() => {}} />);
    await toProvider("onbSourceProvider");
    fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
    fireEvent.click(screen.getByRole("button", { name: "OpenAI" }));
    expect(api.add).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText(en("planRoute")));
    await waitFor(() => expect(api.accountSignIn).toHaveBeenCalledWith("chatgpt"));
    expect(api.add).toHaveBeenCalledWith({ type: "chatgpt" });
  });

  it("asks a custom provider's address on the step, where Escape leaves the field and not the step", async () => {
    const custom: ProviderCatalogEntry = { ...entry(), id: "custom", name: "Custom (OpenAI-compatible)", vendor: null, needsKey: false, baseUrl: null, editableBaseUrl: true };
    const { api } = withPlan();
    api.catalog.mockResolvedValue([custom]);
    render(<Harness onFinish={() => {}} />);
    await toProvider("onbSourceProvider");
    fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
    fireEvent.click(screen.getByRole("button", { name: "Custom (OpenAI-compatible)" }));
    fireEvent.keyDown(screen.getByRole("textbox", { name: en("providerAddress") }), { key: "Escape" });
    expect(screen.queryByRole("textbox", { name: en("providerAddress") })).toBeNull();
    expect(screen.getByRole("heading", { name: en("onbProviderTitle") })).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Custom (OpenAI-compatible)" }));
    fireEvent.change(screen.getByRole("textbox", { name: en("providerAddress") }), { target: { value: "http://192.168.64.1:1234/v1" } });
    fireEvent.click(screen.getByRole("button", { name: en("confirm") }));
    await waitFor(() => expect(api.add).toHaveBeenCalledWith({ type: "custom", baseUrl: "http://192.168.64.1:1234/v1" }));
  });

  it("names a custom provider as it is added on the step, with Enter from the name field", async () => {
    const custom: ProviderCatalogEntry = { ...entry(), id: "custom", name: "Custom (OpenAI-compatible)", vendor: null, needsKey: false, baseUrl: null, editableBaseUrl: true };
    const { api } = withPlan();
    api.catalog.mockResolvedValue([custom]);
    render(<Harness onFinish={() => {}} />);
    await toProvider("onbSourceProvider");
    fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
    fireEvent.click(screen.getByRole("button", { name: "Custom (OpenAI-compatible)" }));
    fireEvent.change(screen.getByRole("textbox", { name: en("providerAddress") }), { target: { value: "http://192.168.1.5:18080/v1" } });
    const name = screen.getByRole("textbox", { name: en("providerName") });
    fireEvent.change(name, { target: { value: " Desk box " } });
    fireEvent.keyDown(name, { key: "Enter" });
    await waitFor(() => expect(api.add).toHaveBeenCalledWith({ type: "custom", label: "Desk box", baseUrl: "http://192.168.1.5:18080/v1" }));
  });

  it("renames a custom provider from its card, where Escape undoes the edit and not the step", async () => {
    const custom: ProviderCatalogEntry = { ...entry(), id: "custom", name: "Custom (OpenAI-compatible)", vendor: null, needsKey: false, baseUrl: null, editableBaseUrl: true };
    const named = (label: string) =>
      openai({ id: "custom", type: "custom", label, name: custom.name, baseUrl: "http://192.168.1.5:18080/v1", hasKey: false, keyHint: "", needsKey: false });
    const { api } = withPlan();
    let kept = [named(custom.name)];
    api.catalog.mockResolvedValue([custom]);
    api.list.mockImplementation(async () => kept);
    api.update.mockImplementation(async (_id: string, patch: Partial<ProviderInstance>) => {
      kept = [named(patch.label?.trim() || custom.name)];
      return { success: true, instance: kept[0] };
    });
    render(<Harness onFinish={() => {}} />);
    await toProvider("onbSourceProvider");
    fireEvent.click(await screen.findByRole("button", { name: custom.name }));
    const field = () => screen.getByRole("textbox", { name: new RegExp(`^${en("providerName")} `) }) as HTMLInputElement;
    expect(field().value).toBe(custom.name);

    fireEvent.change(field(), { target: { value: "Lab" } });
    fireEvent.keyDown(field(), { key: "Escape" });
    expect(field().value).toBe(custom.name);
    expect(screen.getByRole("heading", { name: en("onbProviderTitle") })).toBeTruthy();

    field().focus();
    fireEvent.change(field(), { target: { value: "Desk box" } });
    fireEvent.keyDown(field(), { key: "Enter" });
    await waitFor(() => expect(api.update).toHaveBeenCalledWith("custom", { label: "Desk box" }));
    expect(await screen.findByRole("switch", { name: "Desk box" })).toBeTruthy();
    expect(api.update).toHaveBeenCalledTimes(1);
  });

  it("switches nothing on when the sign-in is cancelled", async () => {
    const { api, settle } = withPlan();
    render(<Harness onFinish={() => {}} />);
    await toProvider("onbSourceProvider");
    fireEvent.click(await signInButton());
    fireEvent.click(await screen.findByRole("button", { name: en("cancel") }));
    expect(api.accountCancel).toHaveBeenCalledWith("chatgpt");
    await settle({ success: false, status: { signedIn: false, cancelled: true } });

    expect(await signInButton()).toBeTruthy();
    expect(api.update).not.toHaveBeenCalled();
    expect(continueButton().disabled).toBe(true);
  });
});

// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import Onboarding, { type SetupOutcome } from "../onboarding/Onboarding";
import { useFirstDownload } from "../onboarding/useFirstDownload";
import { defaultSettings } from "../app/settings";
import { fill } from "../onboarding/text";
import { translations } from "../translations";
import type { AppSettings, Language, ProviderCatalogEntry, ProviderInstance } from "../types";

const en = (key: string) => translations.en[key];

const account = (id: string, name: string, vendor: "openai" | "anthropic"): ProviderCatalogEntry => ({
  id,
  name,
  kind: "account",
  protocol: id === "claude" ? "claude" : "codex",
  vendor,
  keyUrl: null,
  needsKey: false,
  available: true,
  remote: false,
  baseUrl: null,
  editableBaseUrl: false,
  download: 52e6,
});
const chatgpt = account("chatgpt", "ChatGPT", "openai");
const claude = account("claude", "Claude", "anthropic");

const instance = (patch: Partial<ProviderInstance>): ProviderInstance => ({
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

/** A new computer whose sign-in waits for `settle`, as the real one waits for the browser. */
function machine({ catalog = [chatgpt, claude], instances = [] as ProviderInstance[] } = {}) {
  let kept = [...instances];
  let signedIn = false;
  let settle: (answer: unknown) => void = () => {};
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
      listModels: vi.fn(async () => []),
      onProgress: () => () => {},
      downloadModel: vi.fn(() => new Promise(() => {})),
      cancelDownload: vi.fn(async () => ({ success: true })),
    },
    onboarding: {
      start: vi.fn(async () => ({ success: true, record: null })),
      complete: vi.fn(async () => ({ success: true })),
    },
    providers: {
      list: vi.fn(async () => kept.map((item) => ({ ...item }))),
      catalog: vi.fn(async () => catalog),
      scan: vi.fn(async () => ({ success: true, servers: [], checked: 37 })),
      models: vi.fn(async (id: string) => ({
        success: true,
        models: [{ id: "gpt-x", ref: `@${id}/gpt-x`, contextLength: null, maxOutputTokens: null, capabilities: ["completion"], cloud: true, pinned: true, override: null }],
      })),
      add: vi.fn(async ({ type }: { type: string }) => {
        const added = instance({ id: type, type, label: "ChatGPT", name: "ChatGPT", kind: "account", protocol: "codex", enabled: false, pinnedModels: [], hasKey: false, needsKey: false });
        kept = [...kept, added];
        return { success: true, instance: added };
      }),
      update: vi.fn(async (id: string, patch: Partial<ProviderInstance>) => {
        kept = kept.map((item) => (item.id === id ? { ...item, ...patch } : item));
        return { success: true, instance: kept.find((item) => item.id === id) };
      }),
      accountStatus: vi.fn(async () => ({ success: true, status: { signedIn } })),
      accountSignIn: vi.fn(() => new Promise((resolve) => (settle = resolve))),
      accountCancel: vi.fn(async () => ({ success: true })),
      onAccountProgress: vi.fn(() => () => {}),
    },
  };
  (window as unknown as { draggy: unknown }).draggy = api;
  const finishSignIn = async () => {
    await waitFor(() => expect(api.providers.accountSignIn).toHaveBeenCalled());
    await act(async () => {
      signedIn = true;
      settle({ success: true, status: { signedIn: true, email: "me@example.com" } });
    });
  };
  return { api, finishSignIn };
}

function Harness({ onFinish = () => {}, language = "en" }: { onFinish?: (model: string, outcome: SetupOutcome) => void; language?: Language }) {
  const [settings, setSettings] = useState<AppSettings>({ ...defaultSettings, language });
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

const heading = (name: string) => screen.findByRole("heading", { name });
const continueButton = () => screen.getByRole("button", { name: en("onbContinue") }) as HTMLButtonElement;
const accountCard = () => screen.findByRole("radio", { name: /^With your ChatGPT or Claude account/ });
const signInButton = () => screen.findByRole("button", { name: "Sign in with ChatGPT" });

async function toSource() {
  await heading(en("onbWelcomeTitle"));
  fireEvent.click(continueButton());
  await heading(en("onbAppearanceTitle"));
  fireEvent.click(continueButton());
  await heading(en("onbSourceTitle"));
}

async function toSignIn() {
  await toSource();
  fireEvent.click(await accountCard());
  fireEvent.click(continueButton());
  await heading(en("onbAccountTitle"));
}

beforeEach(() => localStorage.setItem("draggy_settings", "{}"));

afterEach(() => {
  cleanup();
  localStorage.clear();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("signing in with an account during setup", () => {
  it("names the accounts first, then this computer, then a key or server", async () => {
    machine();
    render(<Harness />);
    await toSource();
    await accountCard();
    const titles = screen.getAllByRole("radio").map((card) => card.textContent ?? "");
    const order = ["With your ChatGPT or Claude account", en("onbSourceLocal"), en("onbSourceProvider"), en("onbSourceBoth")];
    expect(titles).toHaveLength(order.length);
    order.forEach((title, index) => expect(titles[index].startsWith(title)).toBe(true));
  });

  it("says who receives the conversations, and that a free Claude account is not enough", async () => {
    machine();
    render(<Harness />);
    await toSource();
    const card = await accountCard();
    expect(card.textContent).toContain("OpenAI or Anthropic receives your conversations");
    expect(card.textContent).toContain(en("onbAccountClaudePlan"));
  });

  it("names only the accounts Draggy offers, and leaves the choice out when there are none", async () => {
    machine({ catalog: [chatgpt] });
    render(<Harness />);
    await toSource();
    const card = await screen.findByRole("radio", { name: /^With your ChatGPT account/ });
    expect(card.textContent).not.toContain("Claude");
    cleanup();

    machine({ catalog: [] });
    render(<Harness />);
    await toSource();
    expect(screen.getAllByRole("radio")).toHaveLength(3);
  });

  it("speaks French", async () => {
    machine();
    render(<Harness language="fr" />);
    const next = () => fireEvent.click(screen.getByRole("button", { name: translations.fr.onbContinue }));
    await heading(translations.fr.onbWelcomeTitle);
    next();
    await heading(translations.fr.onbAppearanceTitle);
    next();
    expect(await screen.findByRole("radio", { name: /^Avec votre compte ChatGPT ou Claude/ })).toBeTruthy();
  });

  it("leaves someone without an account on this computer's own model, with no extra click", async () => {
    machine();
    render(<Harness />);
    await toSource();
    expect((await accountCard()).getAttribute("aria-checked")).toBe("false");
    fireEvent.click(continueButton());
    expect(await heading(en("onbModelTitle"))).toBeTruthy();
  });

  it("opens on the sign-ins alone, with no servers, scan or keys", async () => {
    machine({ instances: [instance({})] });
    render(<Harness />);
    await toSignIn();
    expect(await signInButton()).toBeTruthy();
    expect(screen.getByRole("button", { name: "Sign in with Claude" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: en("scanServers") })).toBeNull();
    expect(screen.queryByRole("button", { name: en("addProvider") })).toBeNull();
    expect(screen.queryByText(en("onbKeyStored"))).toBeNull();
    // A key that is already there gives no reason to go on without signing in.
    await act(() => new Promise((resolve) => setTimeout(resolve, 30)));
    expect(continueButton().disabled).toBe(true);
  });

  it("puts the focus on the heading, so a second Enter starts no sign-in", async () => {
    const { api } = machine();
    render(<Harness />);
    await toSignIn();
    await act(() => new Promise((resolve) => setTimeout(resolve, 260)));
    expect(document.activeElement).toBe(await heading(en("onbAccountTitle")));
    expect(api.providers.accountSignIn).not.toHaveBeenCalled();
  });

  it("goes from the choice to a signed-in account and into the app, with no model downloaded", async () => {
    const { api, finishSignIn } = machine();
    const onFinish = vi.fn();
    render(<Harness onFinish={onFinish} />);
    await toSignIn();
    fireEvent.click(await signInButton());
    await waitFor(() => expect(api.providers.accountSignIn).toHaveBeenCalledWith("chatgpt"));
    expect(continueButton().disabled).toBe(true);
    await finishSignIn();
    expect(await screen.findByText(fill(en("signedInAs"), { email: "me@example.com" }))).toBeTruthy();

    await waitFor(() => expect(continueButton().disabled).toBe(false));
    fireEvent.click(continueButton());
    await heading(en("onbPrefsTitle"));
    fireEvent.click(continueButton());
    await heading(en("onbReadyTitle"));
    const start = screen.getByRole("button", { name: en("onbStart") }) as HTMLButtonElement;
    await waitFor(() => expect(start.disabled).toBe(false));
    fireEvent.click(start);
    await waitFor(() => expect(onFinish).toHaveBeenCalledWith("@chatgpt/gpt-x", expect.objectContaining({ path: "provider" })));
    expect(api.onboarding.complete).toHaveBeenCalledWith("provider");
    expect(api.gguf.downloadModel).not.toHaveBeenCalled();
  });

  it("goes back to the choice while a sign-in waits, and on to this computer's model", async () => {
    const { api } = machine();
    render(<Harness />);
    await toSignIn();
    fireEvent.click(await signInButton());
    await waitFor(() => expect(api.providers.accountSignIn).toHaveBeenCalled());
    fireEvent.click(screen.getByRole("button", { name: en("onbBack") }));
    await heading(en("onbSourceTitle"));
    expect((await accountCard()).getAttribute("aria-checked")).toBe("true");
    fireEvent.click(screen.getByRole("radio", { name: new RegExp(`^${en("onbSourceLocal")}`) }));
    fireEvent.click(continueButton());
    expect(await heading(en("onbModelTitle"))).toBeTruthy();
  });

  it("still knows the account after going back and forward again", async () => {
    const { finishSignIn } = machine();
    render(<Harness />);
    await toSignIn();
    fireEvent.click(await signInButton());
    await finishSignIn();
    await waitFor(() => expect(continueButton().disabled).toBe(false));
    fireEvent.click(screen.getByRole("button", { name: en("onbBack") }));
    await heading(en("onbSourceTitle"));
    fireEvent.click(continueButton());
    await heading(en("onbAccountTitle"));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Sign in with ChatGPT" })).toBeNull());
    await waitFor(() => expect(continueButton().disabled).toBe(false));
  });
});

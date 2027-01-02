// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import ProvidersPage from "../settings/ProvidersPage";
import { translations } from "../translations";
import { fill } from "../onboarding/text";
import type { DiscoveredServer, ProviderCatalogEntry, ProviderInstance, ScanProgress } from "../types";

const en = (key: string) => translations.en[key];

const entry = (id: string, over: Partial<ProviderCatalogEntry> = {}): ProviderCatalogEntry =>
  ({ id, name: id, kind: "cloud", protocol: "openai", keyUrl: null, needsKey: true, available: true, baseUrl: null, editableBaseUrl: false, ...over }) as ProviderCatalogEntry;

const instance = (id: string, over: Partial<ProviderInstance> = {}): ProviderInstance => ({
  id, type: id, label: id, name: id, kind: "cloud", protocol: "openai", baseUrl: "https://api.example.com/v1", enabled: false,
  pinnedModels: [], promptProfile: "auto", modelOverrides: {}, hasKey: false, keyHint: "", needsKey: true, newModels: [], ...over,
});

/** A fake main that keeps what it is told, the way the registry does, and answers with its view. */
function stubMain({ instances = [] as ProviderInstance[], catalog = [entry("openai")], servers = [] as DiscoveredServer[] } = {}) {
  let kept = instances;
  const find = (id: string) => kept.find((item) => item.id === id)!;
  const api = {
    catalog: vi.fn(async () => catalog),
    list: vi.fn(async () => kept.map((item) => ({ ...item }))),
    scan: vi.fn(async (): Promise<unknown> => ({ success: true, servers, checked: 37, silent: [] as number[] })),
    onScanProgress: vi.fn((_callback: (progress: ScanProgress) => void) => () => {}),
    add: vi.fn(async (input: { type: string; baseUrl?: string }) => {
      const added = instance(input.type, { kind: "local", needsKey: false, baseUrl: input.baseUrl ?? "" });
      kept = [...kept, added];
      return { success: true, instance: added };
    }),
    update: vi.fn(async (id: string, patch: Partial<ProviderInstance>) => {
      kept = kept.map((item) => (item.id === id ? { ...item, ...patch } : item));
      return { success: true, instance: find(id) };
    }),
    setKey: vi.fn(async (id: string, key: string) => {
      kept = kept.map((item) => (item.id === id ? { ...item, hasKey: Boolean(key), keyHint: key.slice(-4) } : item));
      return { success: true, instance: find(id) };
    }),
    remove: vi.fn(async (id: string) => {
      kept = kept.filter((item) => item.id !== id);
      return { success: true };
    }),
    test: vi.fn(async () => ({ success: true, count: 0 })),
    models: vi.fn(async (id: string) => ({
      success: true,
      models: ["m-1", "m-2"].map((model) => ({ id: model, ref: `@${id}/${model}`, capabilities: ["completion"], cloud: false, pinned: find(id).pinnedModels.includes(model), noise: false, override: null })),
    })),
  };
  (window as unknown as { draggy: unknown }).draggy = { providers: api };
  return api;
}

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

const settled = () => new Promise((resolve) => setTimeout(resolve, 0));
const page = () => render(<ProvidersPage engineModels={[{ name: "a.gguf", size: 1 }, { name: "b.gguf", size: 1 }, { name: "c.gguf", size: 1 }] as never} t={en} />);
const expand = async (label: string) => fireEvent.click((await screen.findAllByRole("button", { name: label }))[0]);

describe("the Providers page", () => {
  it("scans once when it opens, and offers only the servers not added yet", async () => {
    const api = stubMain({
      instances: [instance("ollama", { kind: "local", needsKey: false, baseUrl: "http://127.0.0.1:11434" })],
      servers: [
        { type: "ollama", name: "Ollama", port: 11434, baseUrl: "http://127.0.0.1:11434/v1", guessed: false, needsKey: false },
        { type: "lmstudio", name: "LM Studio", port: 1234, baseUrl: "http://127.0.0.1:1234/v1", guessed: false, needsKey: false },
      ],
    });
    page();
    await screen.findByRole("button", { name: "LM Studio" });
    expect(screen.getAllByRole("button", { name: /^(ollama|Ollama)$/ })).toHaveLength(1);
    expect(screen.getAllByText(en("engineAbout")).length).toBeGreaterThan(0);
    expect(api.scan).toHaveBeenCalledTimes(1);
  });

  const lmStudio = { type: "lmstudio", name: "LM Studio", port: 1234, baseUrl: "http://127.0.0.1:1234/v1", guessed: false, needsKey: false };
  const ticks = () => screen.getAllByRole("checkbox").map((box) => box.getAttribute("aria-checked") ?? String((box as HTMLInputElement).checked));

  it("adds a found server with its address, switches it on, and ticks its models for the menu", async () => {
    const api = stubMain({ servers: [lmStudio] });
    page();
    await expand("LM Studio");
    fireEvent.click(await screen.findByRole("button", { name: "Use LM Studio" }));
    await waitFor(() => expect(api.update).toHaveBeenCalledWith("lmstudio", { enabled: true }));
    expect(api.add).toHaveBeenCalledWith({ type: "lmstudio", baseUrl: "http://127.0.0.1:1234/v1" });
    await waitFor(() => expect(ticks()).toEqual(["true", "true"]));
    expect((await api.list())[0].pinnedModels).toEqual(["m-1", "m-2"]);
  });

  it("switches a server on and ticks its models once the key it was waiting for is saved", async () => {
    const api = stubMain({ instances: [instance("custom", { needsKey: false, baseUrl: "http://127.0.0.1:8000/v1" })], catalog: [entry("custom", { needsKey: false })] });
    page();
    await expand("custom");
    const field = await screen.findByLabelText("API key custom");
    fireEvent.change(field, { target: { value: "local-key-1" } });
    fireEvent.keyDown(field, { key: "Enter" });
    await waitFor(() => expect(api.update).toHaveBeenCalledWith("custom", { enabled: true, pinnedModels: ["m-1", "m-2"], seenModels: ["m-1", "m-2"] }));
  });

  it("leaves the ticks the user took away when the server is switched off and on again", async () => {
    const api = stubMain({ instances: [instance("lmstudio", { kind: "local", needsKey: false, enabled: true, pinnedModels: ["m-1"] })] });
    page();
    await expand("lmstudio");
    fireEvent.click(await screen.findByRole("checkbox", { name: "m-1" }));
    await waitFor(async () => expect((await api.list())[0].pinnedModels).toEqual([]));
    for (const on of ["false", "true"]) {
      fireEvent.click(screen.getByRole("switch", { name: "lmstudio" }));
      await waitFor(() => expect(screen.getByRole("switch", { name: "lmstudio" }).getAttribute("aria-checked")).toBe(on));
    }
    await settled();
    expect((await api.list())[0].pinnedModels).toEqual([]);
  });

  it("shows the scan's progress as ports are checked, then that it found nothing", async () => {
    const api = stubMain();
    let report: (progress: ScanProgress) => void = () => {};
    let finish: (answer: unknown) => void = () => {};
    api.onScanProgress.mockImplementation((callback) => {
      report = callback;
      return () => {};
    });
    api.scan.mockImplementation(() => new Promise((resolve) => (finish = resolve)));
    page();
    expect(await screen.findByText(en("scanStarting"))).toBeTruthy();
    act(() => report({ checked: 14, total: 37, found: 0 }));
    expect(screen.getByText("Checking ports: 14 of 37")).toBeTruthy();
    await act(async () => finish({ success: true, servers: [], checked: 12, silent: [] }));
    expect(screen.getByText("Looked at 12 open ports · No local servers found")).toBeTruthy();
    expect(screen.getByText(en("scanTypeAddress"))).toBeTruthy();
    act(() => report({ checked: 37, total: 37, found: 0 }));
    expect(screen.getByText("Looked at 12 open ports · No local servers found")).toBeTruthy();
  });

  it("counts the servers a scan found, and offers each with its switch", async () => {
    stubMain({
      servers: [
        { type: "lmstudio", name: "LM Studio", port: 1234, baseUrl: "http://127.0.0.1:1234/v1", guessed: false, needsKey: false },
        { type: "openai-compatible", name: "OpenAI-compatible server", port: 3000, baseUrl: "http://127.0.0.1:3000", guessed: true, needsKey: false },
      ],
    });
    page();
    expect(await screen.findByText("Looked at 37 open ports · Found 2 servers")).toBeTruthy();
    expect(screen.getByRole("button", { name: "LM Studio" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Port 3000" })).toBeTruthy();
  });

  it("names each found generic server after its port, so two never share a name", async () => {
    const generic = (port: number) => ({ type: "openai-compatible", name: "OpenAI-compatible server", port, baseUrl: `http://127.0.0.1:${port}/v1`, guessed: true, needsKey: false });
    const api = stubMain({ servers: [generic(8001), generic(9000)] });
    page();
    for (const [count, port] of [[1, 8001], [2, 9000]]) {
      await expand(`Port ${port}`);
      fireEvent.click(await screen.findByRole("button", { name: "Use OpenAI-compatible server" }));
      await waitFor(() => expect(api.add).toHaveBeenCalledTimes(count));
    }
    expect(api.add.mock.calls.map(([input]) => input)).toEqual([
      { type: "openai-compatible", label: "Port 8001", baseUrl: "http://127.0.0.1:8001/v1" },
      { type: "openai-compatible", label: "Port 9000", baseUrl: "http://127.0.0.1:9000/v1" },
    ]);
  });

  it("gives each found server the tile it keeps once it is switched on", async () => {
    stubMain({ servers: [8001, 9000].map((port) => ({ type: "openai-compatible", name: "OpenAI-compatible server", port, baseUrl: `http://127.0.0.1:${port}/v1`, guessed: true, needsKey: false })) });
    page();
    const tile = async (name: string) => (await screen.findByRole("button", { name })).querySelector<HTMLElement>("[style*=background-color]");
    const before = await tile("Port 8001");
    expect(before?.textContent).toBe("P");
    expect(before?.style.backgroundColor).not.toBe((await tile("Port 9000"))?.style.backgroundColor);
    await expand("Port 8001");
    fireEvent.click(await screen.findByRole("button", { name: "Use OpenAI-compatible server" }));
    await waitFor(async () => expect((await tile("Port 8001"))?.style.backgroundColor).toBe(before?.style.backgroundColor));
  });

  it("lists a server saved under the long name of earlier versions by its port", async () => {
    stubMain({ instances: [8001, 9000].map((port) => instance(`s-${port}`, { kind: "local", needsKey: false, label: `OpenAI-compatible server (:${port})` })) });
    page();
    expect(await screen.findByRole("button", { name: "Port 8001" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Port 9000" })).toBeTruthy();
  });

  it("names a second custom provider without a name after its address", async () => {
    const api = stubMain({ instances: [instance("custom", { label: "Custom (OpenAI-compatible)" })], catalog: [customEntry()] });
    page();
    await addCustom();
    await waitFor(() => expect(api.add).toHaveBeenCalledWith({ type: "custom", label: "127.0.0.1:1234", baseUrl: "http://127.0.0.1:1234/v1" }));
  });

  it("names the usual ports that are open but gave no answer", async () => {
    const api = stubMain();
    api.scan.mockResolvedValue({ success: true, servers: [], checked: 3, silent: [8000] });
    page();
    expect(await screen.findByText(fill(en("scanSilent_one"), { ports: "8000" }))).toBeTruthy();
    api.scan.mockResolvedValue({ success: true, servers: [], checked: 3, silent: [8000, 8080] });
    fireEvent.click(screen.getByRole("button", { name: en("scanServers") }));
    expect(await screen.findByText(fill(en("scanSilent_other"), { ports: "8000, 8080" }))).toBeTruthy();
  });

  it("asks for the key of a found server that needs one, and only then adds it, stores the key and switches it on", async () => {
    const api = stubMain({
      servers: [{ type: "openai-compatible", name: "OpenAI-compatible server", port: 8000, baseUrl: "http://127.0.0.1:8000/v1", guessed: true, needsKey: true }],
    });
    page();
    await expand("Port 8000");
    const use = await screen.findByRole("button", { name: "Use OpenAI-compatible server" });
    expect(use.hasAttribute("disabled")).toBe(true);
    expect(screen.getByText(en("stateNeedsKey"))).toBeTruthy();
    expect(screen.getByText(new RegExp(en("foundNeedsKey")))).toBeTruthy();
    const field = screen.getByLabelText("API key OpenAI-compatible server") as HTMLInputElement;
    expect(field.type).toBe("password");
    fireEvent.change(field, { target: { value: " local-key-1 " } });
    fireEvent.click(use);
    await waitFor(() => expect(api.update).toHaveBeenCalledWith("openai-compatible", { enabled: true }));
    expect(api.setKey).toHaveBeenCalledWith("openai-compatible", "local-key-1");
    expect(api.setKey.mock.invocationCallOrder[0]).toBeLessThan(api.update.mock.invocationCallOrder[0]);
    // The stored key can be changed later, though the server's type never needs one.
    expect((await screen.findByLabelText("API key openai-compatible")).getAttribute("placeholder")).toBe("•••• ey-1");
  });

  it("keeps the typed key and says so when a found server's key can't be saved", async () => {
    const api = stubMain({
      servers: [{ type: "openai-compatible", name: "OpenAI-compatible server", port: 8000, baseUrl: "http://127.0.0.1:8000/v1", guessed: true, needsKey: true }],
    });
    api.setKey.mockResolvedValue({ success: false, error: { kind: "provider-unknown-error" } } as never);
    page();
    await expand("Port 8000");
    const field = (await screen.findByLabelText("API key OpenAI-compatible server")) as HTMLInputElement;
    fireEvent.change(field, { target: { value: "local-key-1" } });
    fireEvent.click(screen.getByRole("button", { name: "Use OpenAI-compatible server" }));
    expect(await screen.findByText(en("serverAddFailed"))).toBeTruthy();
    expect((screen.getByLabelText("API key OpenAI-compatible server") as HTMLInputElement).value).toBe("local-key-1");
    expect(api.remove).toHaveBeenCalledWith("openai-compatible");
    expect(api.update).not.toHaveBeenCalled();
  });

  it("says that a guessed server is a program Draggy cannot name, and adds nothing by itself", async () => {
    const api = stubMain({
      servers: [{ type: "openai-compatible", name: "OpenAI-compatible server", port: 18432, baseUrl: "http://127.0.0.1:18432/v1", guessed: true, needsKey: false }],
    });
    page();
    await expand("Port 18432");
    expect(await screen.findByText(fill(en("foundGuessHint"), { host: "127.0.0.1:18432" }))).toBeTruthy();
    expect(api.add).not.toHaveBeenCalled();
    expect(api.update).not.toHaveBeenCalled();
  });

  it("offers a server at the network address as a custom provider, and stops offering one added by hand", async () => {
    const lan = { type: "custom", name: "OpenAI-compatible server", port: 8000, baseUrl: "http://192.168.1.20:8000/v1", guessed: true, needsKey: false };
    const byHand = { type: "openai-compatible", name: "OpenAI-compatible server", port: 9000, baseUrl: "http://127.0.0.1:9000/v1", guessed: true, needsKey: false };
    const api = stubMain({ instances: [instance("custom", { label: "Mine", baseUrl: "http://localhost:9000/v1" })], servers: [lan, byHand] });
    page();
    await expand("Port 8000");
    expect(screen.queryByRole("button", { name: "Port 9000" })).toBeNull();
    fireEvent.click(await screen.findByRole("button", { name: "Use OpenAI-compatible server" }));
    await waitFor(() => expect(api.add).toHaveBeenCalledWith({ type: "custom", label: "Port 8000", baseUrl: lan.baseUrl }));
  });

  it("says the scan failed rather than that it found nothing", async () => {
    const api = stubMain();
    api.scan.mockRejectedValue(new Error("ipc down"));
    page();
    expect(await screen.findByText(en("scanFailed"))).toBeTruthy();
    expect(screen.queryByText(/No local servers found/)).toBeNull();
  });

  it("says when a found server cannot be switched on", async () => {
    const api = stubMain({ servers: [{ type: "lmstudio", name: "LM Studio", port: 1234, baseUrl: "http://127.0.0.1:1234/v1", guessed: false, needsKey: false }] });
    api.add.mockResolvedValue({ success: false, error: { kind: "provider-unknown-error" } } as never);
    page();
    await expand("LM Studio");
    fireEvent.click(await screen.findByRole("button", { name: "Use LM Studio" }));
    expect(await screen.findByText(en("serverAddFailed"))).toBeTruthy();
    expect(api.update).not.toHaveBeenCalled();
  });

  it("keeps a keyed provider off until it has a key, and never shows the key back", async () => {
    const api = stubMain({ instances: [instance("openai")] });
    page();
    await expand("openai");
    const toggle = await screen.findByRole("switch", { name: "openai" });
    expect(toggle.hasAttribute("disabled")).toBe(true);

    const field = screen.getByLabelText("API key openai") as HTMLInputElement;
    expect(field.type).toBe("password");
    fireEvent.change(field, { target: { value: "sk-secret-1234" } });
    fireEvent.keyDown(field, { key: "Enter" });
    await waitFor(() => expect(api.setKey).toHaveBeenCalledWith("openai", "sk-secret-1234"));
    await waitFor(() => expect(screen.getByRole("switch", { name: "openai" }).hasAttribute("disabled")).toBe(false));
    expect(field.value).toBe("");
    expect(document.body.innerHTML).not.toContain("sk-secret");
  });

  it("pins a model with its tick box, and unpins it again", async () => {
    const api = stubMain({ instances: [instance("openai", { hasKey: true, keyHint: "1234", enabled: true })] });
    page();
    await expand("openai");
    const model = (await screen.findByRole("checkbox", { name: "m-2" })) as HTMLInputElement;
    expect(model.checked).toBe(false);
    fireEvent.click(model);
    await waitFor(() => expect(api.update).toHaveBeenCalledWith("openai", { pinnedModels: ["m-2"], seenModels: ["m-1", "m-2"] }));
    await waitFor(() => expect((screen.getByRole("checkbox", { name: "m-2" }) as HTMLInputElement).checked).toBe(true));
    expect(api.update).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByText("m-2"));
    await waitFor(() => expect(api.update).toHaveBeenLastCalledWith("openai", { pinnedModels: [] }));
    expect(api.update).toHaveBeenCalledTimes(2);
  });

  it("drops a composer Yes when tools are turned off here", async () => {
    const { forceCapability, recalledCapabilities } = await import("../llama");
    await forceCapability("@ollama/m-1", "tools", true);
    const api = stubMain({ instances: [instance("ollama", { kind: "local", needsKey: false, enabled: true })] });
    api.models.mockResolvedValue({
      success: true,
      models: [{ id: "m-1", ref: "@ollama/m-1", capabilities: ["completion", "tools"], cloud: false, noise: false, pinned: false, override: null }],
    });
    page();
    await expand("ollama");
    fireEvent.click(await screen.findByRole("button", { name: /^Tools/ }));
    fireEvent.click((await screen.findAllByRole("menuitemradio", { name: en("answerNo") }))[0]);
    await waitFor(async () => expect(await recalledCapabilities("@ollama/m-1")).toEqual([]));
    expect(api.update).toHaveBeenLastCalledWith("ollama", { modelOverrides: { "m-1": { tools: false } } });
  });

  it("says when thinking is not known yet, takes the user's word for it, and goes back to finding out", async () => {
    const api = stubMain({ instances: [instance("custom", { needsKey: false, enabled: true })] });
    const model = { id: "m-1", ref: "@custom/m-1", capabilities: ["completion", "tools"], unknown: ["thinking"], cloud: true, noise: false, pinned: false, override: null };
    api.models.mockResolvedValue({ success: true, models: [model] } as never);
    page();
    await expand("custom");
    const thinking = async (choice: string) => (await screen.findAllByRole("menuitemradio", { name: new RegExp(`^${en(choice)}`) }))[2];
    const openMenu = async (shown: string) => fireEvent.click(await screen.findByRole("button", { name: shown }));

    await openMenu("Tools · Thinking?");
    expect((await thinking("automatic")).textContent).toContain(en("capabilityUnknown"));
    fireEvent.click(await thinking("answerNo"));
    await waitFor(() => expect(api.update).toHaveBeenLastCalledWith("custom", { modelOverrides: { "m-1": { thinking: false } } }));

    await openMenu("Tools");
    expect((await thinking("answerNo")).getAttribute("aria-checked")).toBe("true");
    // By now an answer has shown that it thinks.
    api.models.mockResolvedValue({ success: true, models: [{ ...model, capabilities: ["completion", "tools", "thinking"], unknown: [] }] } as never);
    fireEvent.click(await thinking("automatic"));
    await waitFor(() => expect(api.update).toHaveBeenLastCalledWith("custom", { modelOverrides: { "m-1": {} } }));
    expect(await screen.findByRole("button", { name: "Tools · Thinking" })).toBeTruthy();
  });

  it("names a local server's cloud model tick box with its Cloud badge", async () => {
    const api = stubMain({ instances: [instance("ollama", { kind: "local", needsKey: false, enabled: true })] });
    api.models.mockResolvedValue({
      success: true,
      models: [{ id: "big:cloud", ref: "@ollama/big:cloud", capabilities: ["completion"], cloud: true, noise: false, pinned: false, override: null }],
    });
    page();
    await expand("ollama");
    expect(await screen.findByRole("checkbox", { name: `big:cloud ${en("cloudModelBadge")}` })).toBeTruthy();
  });

  it("shows the address of a provider that only providers.json knows, and adds it only once confirmed", async () => {
    const api = stubMain({ catalog: [entry("newcloud", { remote: true, baseUrl: "https://api.newcloud.example/v1" })] });
    page();
    fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
    fireEvent.click(await screen.findByRole("button", { name: "newcloud" }));
    expect(screen.getByText("https://api.newcloud.example/v1")).toBeTruthy();
    expect(api.add).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: en("confirm") }));
    await waitFor(() => expect(api.add).toHaveBeenCalledWith({ type: "newcloud" }));
  });

  it("asks for a custom provider's address in the Add list, and adds it with that address", async () => {
    const api = stubMain({ catalog: [entry("custom", { name: "Custom (OpenAI-compatible)", needsKey: false, editableBaseUrl: true, baseUrl: null })] });
    page();
    fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
    fireEvent.click(await screen.findByRole("button", { name: "Custom (OpenAI-compatible)" }));
    const field = screen.getByRole("textbox", { name: en("providerAddress") });
    expect(document.activeElement).toBe(field);
    expect(api.add).not.toHaveBeenCalled();
    fireEvent.change(field, { target: { value: " http://192.168.64.1:1234/v1 " } });
    fireEvent.keyDown(field, { key: "Enter" });
    await waitFor(() => expect(api.add).toHaveBeenCalledWith({ type: "custom", baseUrl: "http://192.168.64.1:1234/v1" }));
    expect(await screen.findByRole("switch", { name: "custom" })).toBeTruthy();
  });

  it("names a custom provider as it is added, and leaves a blank name to the catalog's", async () => {
    const api = stubMain({ catalog: [entry("custom", { name: "Custom (OpenAI-compatible)", needsKey: false, editableBaseUrl: true, baseUrl: null })] });
    api.add.mockImplementation(async () => ({ success: true, instance: instance(`custom-${api.add.mock.calls.length}`, { type: "custom", needsKey: false }) }));
    page();
    for (const typed of ["  Desk box ", "   "]) {
      fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
      fireEvent.click(await screen.findByRole("button", { name: "Custom (OpenAI-compatible)" }));
      expect(document.activeElement).toBe(screen.getByRole("textbox", { name: en("providerAddress") }));
      fireEvent.change(screen.getByRole("textbox", { name: en("providerAddress") }), { target: { value: "http://192.168.1.5:18080/v1" } });
      const name = screen.getByRole("textbox", { name: en("providerName") }) as HTMLInputElement;
      expect(name.placeholder).toBe("Custom (OpenAI-compatible)");
      expect(name.maxLength).toBe(80);
      fireEvent.change(name, { target: { value: typed } });
      fireEvent.keyDown(name, { key: "Enter" });
      await waitFor(() => expect(screen.queryByRole("textbox", { name: en("providerName") })).toBeNull());
    }
    expect(api.add.mock.calls.map(([input]) => input)).toStrictEqual([
      { type: "custom", label: "Desk box", baseUrl: "http://192.168.1.5:18080/v1" },
      { type: "custom", label: undefined, baseUrl: "http://192.168.1.5:18080/v1" },
    ]);
  });

  it("forgets a typed name when the custom form is closed", async () => {
    stubMain({ catalog: [entry("custom", { name: "Custom (OpenAI-compatible)", needsKey: false, editableBaseUrl: true, baseUrl: null })] });
    page();
    fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
    fireEvent.click(await screen.findByRole("button", { name: "Custom (OpenAI-compatible)" }));
    const name = screen.getByRole("textbox", { name: en("providerName") });
    fireEvent.change(name, { target: { value: "Desk box" } });
    fireEvent.keyDown(name, { key: "Escape" });
    expect(screen.queryByRole("textbox", { name: en("providerName") })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Custom (OpenAI-compatible)" }));
    expect((screen.getByRole("textbox", { name: en("providerName") }) as HTMLInputElement).value).toBe("");
  });

  const endpoint = (id: string, label: string, port: number) =>
    instance(id, { type: id.startsWith("custom") ? "custom" : "openai-compatible", label, name: "Custom (OpenAI-compatible)", needsKey: false, baseUrl: `http://192.168.1.5:${port}/v1` });
  const nameField = (label: string) => screen.getByRole("textbox", { name: `${en("providerName")} ${label}` }) as HTMLInputElement;

  it("renames a custom provider from its details once, and keeps each provider's own name as the pick moves", async () => {
    const api = stubMain({ instances: [endpoint("custom", "Custom (OpenAI-compatible)", 18080), endpoint("openai-compatible", "LAN box", 8000)] });
    page();
    await expand("Custom (OpenAI-compatible)");
    const field = nameField("Custom (OpenAI-compatible)");
    expect(field.maxLength).toBe(80);
    field.focus();
    fireEvent.change(field, { target: { value: "  Desk box " } });
    fireEvent.keyDown(field, { key: "Enter" });
    field.blur();
    await waitFor(() => expect(api.update).toHaveBeenCalledWith("custom", { label: "Desk box" }));
    expect(await screen.findByRole("button", { name: "Desk box" })).toBeTruthy();
    expect(nameField("Desk box").value).toBe("Desk box");
    expect(api.update).toHaveBeenCalledTimes(1);

    await expand("LAN box");
    expect(nameField("LAN box").value).toBe("LAN box");
    await expand("Desk box");
    expect(nameField("Desk box").value).toBe("Desk box");
  });

  it("gives a cleared name back as the catalog's, and saves nothing when the name did not change", async () => {
    const api = stubMain({ instances: [endpoint("custom", "Desk box", 18080)] });
    api.update.mockImplementation(async (id: string, patch: Partial<ProviderInstance>) => {
      const label = patch.label?.trim() || "Custom (OpenAI-compatible)";
      const changed = endpoint(id, label, 18080);
      api.list.mockResolvedValue([changed]);
      return { success: true, instance: changed };
    });
    page();
    await expand("Desk box");
    fireEvent.blur(nameField("Desk box"));
    expect(api.update).not.toHaveBeenCalled();

    fireEvent.change(nameField("Desk box"), { target: { value: "   " } });
    fireEvent.blur(nameField("Desk box"));
    await waitFor(() => expect(api.update).toHaveBeenCalledWith("custom", { label: "" }));
    await waitFor(() => expect(nameField("Custom (OpenAI-compatible)").value).toBe("Custom (OpenAI-compatible)"));
  });

  it("follows a rename made elsewhere, and never writes the old name back", async () => {
    const api = stubMain({ instances: [endpoint("custom", "Desk box", 18080)] });
    page();
    await expand("Desk box");
    api.list.mockResolvedValue([endpoint("custom", "Bench", 18080)]);
    fireEvent.click(screen.getByRole("switch", { name: "Desk box" }));
    await waitFor(() => expect(nameField("Bench").value).toBe("Bench"));
    fireEvent.blur(nameField("Bench"));
    expect(api.update).toHaveBeenCalledTimes(1);
  });

  it("undoes a name being typed on Escape, without saving it", async () => {
    const api = stubMain({ instances: [endpoint("custom", "Desk box", 18080)] });
    page();
    await expand("Desk box");
    fireEvent.change(nameField("Desk box"), { target: { value: "Lab" } });
    fireEvent.keyDown(nameField("Desk box"), { key: "Escape" });
    expect(nameField("Desk box").value).toBe("Desk box");
    fireEvent.blur(nameField("Desk box"));
    expect(api.update).not.toHaveBeenCalled();
  });

  it("offers no name field for a provider that is one service, and names the endpoint being removed", async () => {
    stubMain({ instances: [instance("openai"), endpoint("custom", "Desk box", 18080)] });
    page();
    await expand("openai");
    expect(screen.queryByRole("textbox", { name: new RegExp(`^${en("providerName")} `) })).toBeNull();
    await expand("Desk box");
    fireEvent.click(screen.getByRole("button", { name: en("remove") }));
    expect(screen.getByRole("dialog").textContent).toContain(fill(en("removeProviderTitle"), { name: "Desk box" }));
  });

  it("leaves the generic server, which only names found servers, out of the Add list", async () => {
    stubMain({
      catalog: [
        entry("custom", { name: "Custom (OpenAI-compatible)", needsKey: false, editableBaseUrl: true, baseUrl: null }),
        entry("openai-compatible", { name: "OpenAI-compatible server", kind: "local", needsKey: false, editableBaseUrl: true, baseUrl: "http://127.0.0.1:8000/v1" }),
      ],
    });
    page();
    fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
    expect(await screen.findByRole("button", { name: "Custom (OpenAI-compatible)" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /OpenAI-compatible server/ })).toBeNull();
  });

  const customEntry = () => entry("custom", { name: "Custom (OpenAI-compatible)", needsKey: false, editableBaseUrl: true, baseUrl: null });
  const addCustom = async () => {
    fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
    fireEvent.click((await screen.findAllByRole("button", { name: "Custom (OpenAI-compatible)" })).at(-1)!);
    fireEvent.change(screen.getByRole("textbox", { name: en("providerAddress") }), { target: { value: "http://127.0.0.1:1234/v1" } });
    fireEvent.click(screen.getByRole("button", { name: en("confirm") }));
  };
  const listed = (ids: string[], noise: string[] = []) => ({
    success: true,
    models: [...ids, ...noise].map((id) => ({ id, ref: `@custom/${id}`, capabilities: ["completion"], cloud: false, pinned: false, noise: noise.includes(id), override: null })),
  });

  it("switches an added provider on with the chat models it lists ticked, and no embedding model", async () => {
    const api = stubMain({ catalog: [customEntry()] });
    api.models.mockResolvedValueOnce(listed(["m-1", "m-2"], ["nomic-embed-text"]) as never);
    page();
    await addCustom();
    await waitFor(() => expect(api.update).toHaveBeenCalledWith("custom", { enabled: true, pinnedModels: ["m-1", "m-2"], seenModels: ["m-1", "m-2", "nomic-embed-text"] }));
    await waitFor(() => expect(screen.getByRole("switch", { name: "custom" }).getAttribute("aria-checked")).toBe("true"));
    expect(api.update).toHaveBeenCalledTimes(1);
  });

  it("leaves an added provider off when its listing fails", async () => {
    const api = stubMain({ catalog: [customEntry()] });
    api.models.mockImplementation(async () => ({ success: false, error: { kind: "provider-unreachable" } }) as never);
    page();
    await addCustom();
    await waitFor(() => expect(api.models).toHaveBeenCalled());
    await settled();
    expect(api.update).not.toHaveBeenCalled();
    expect(screen.getByRole("switch", { name: "custom" }).getAttribute("aria-checked")).toBe("false");
  });

  it.each([
    ["no models", listed([])],
    ["only models that are not for chat", listed([], ["nomic-embed-text", "whisper-1"])],
  ])("leaves an added provider off when it lists %s", async (_, answer) => {
    const api = stubMain({ catalog: [customEntry()] });
    api.models.mockResolvedValue(answer as never);
    page();
    await addCustom();
    await waitFor(() => expect(api.models).toHaveBeenCalled());
    await settled();
    expect(api.update).not.toHaveBeenCalled();
  });

  it("leaves an added provider alone when it already has a model ticked", async () => {
    const api = stubMain({ catalog: [customEntry()] });
    api.add.mockImplementation(async () => ({ success: true, instance: instance("custom", { kind: "local", needsKey: false, pinnedModels: ["m-1"] }) }) as never);
    page();
    await addCustom();
    await waitFor(() => expect(api.add).toHaveBeenCalled());
    await settled();
    expect(api.models).not.toHaveBeenCalled();
    expect(api.update).not.toHaveBeenCalled();
  });

  it("keeps the switch the user flipped while the listing was on its way", async () => {
    const api = stubMain({ catalog: [customEntry()] });
    let answer: (value: unknown) => void = () => {};
    api.models.mockImplementationOnce(() => new Promise((resolve) => (answer = resolve)) as never);
    page();
    await addCustom();
    await waitFor(() => expect(api.models).toHaveBeenCalled());
    fireEvent.click(await screen.findByRole("switch", { name: "custom" }));
    await waitFor(() => expect(api.update).toHaveBeenCalledWith("custom", { enabled: true }));
    fireEvent.click(screen.getByRole("switch", { name: "custom" }));
    await waitFor(() => expect(api.update).toHaveBeenLastCalledWith("custom", { enabled: false }));
    const changes = api.update.mock.calls.length;
    await api.update("custom", { pinnedModels: ["m-2"] });
    answer(listed(["m-1", "m-2"]));
    await settled();
    expect(api.update).toHaveBeenCalledTimes(changes + 1);
  });

  it("leaves every model off when the user ticked one and took it away again while the server answered", async () => {
    const api = stubMain({ servers: [lmStudio] });
    let answer: (value: unknown) => void = () => {};
    page();
    await expand("LM Studio");
    api.models.mockReturnValue(new Promise((resolve) => { answer = resolve; }) as never);
    fireEvent.click(await screen.findByRole("button", { name: "Use LM Studio" }));
    await waitFor(() => expect(api.models).toHaveBeenCalled());
    await api.update("lmstudio", { pinnedModels: [], seenModels: ["m-1", "m-2"] });
    answer(listed(["m-1", "m-2"]));
    await settled();
    expect((await api.list())[0].pinnedModels).toEqual([]);
  });

  it("does not switch on a keyed provider that has no key yet, even when it lists models", async () => {
    const api = stubMain({ catalog: [entry("openai")] });
    api.add.mockImplementation(async () => ({ success: true, instance: instance("openai") }) as never);
    page();
    fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
    fireEvent.click(await screen.findByRole("button", { name: "openai" }));
    await waitFor(() => expect(api.add).toHaveBeenCalled());
    await settled();
    expect(api.models).not.toHaveBeenCalled();
    expect(api.update).not.toHaveBeenCalled();
  });

  it("says why an add was refused, and keeps the address to correct", async () => {
    const api = stubMain({ catalog: [entry("custom", { name: "Custom (OpenAI-compatible)", needsKey: false, editableBaseUrl: true, baseUrl: null })] });
    api.add.mockImplementation(async () => ({ success: false, error: { kind: "provider-unknown-error", message: "That address is not a URL." } }) as never);
    page();
    fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
    fireEvent.click(await screen.findByRole("button", { name: "Custom (OpenAI-compatible)" }));
    fireEvent.change(screen.getByRole("textbox", { name: en("providerAddress") }), { target: { value: "not a url" } });
    fireEvent.click(screen.getByRole("button", { name: en("confirm") }));
    expect(await screen.findByText(en("providerChangeFailed"))).toBeTruthy();
    expect(api.add).toHaveBeenCalledWith({ type: "custom", baseUrl: "not a url" });
    expect((screen.getByRole("textbox", { name: en("providerAddress") }) as HTMLInputElement).value).toBe("not a url");
    expect(screen.queryByRole("switch", { name: "custom" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: en("cancel") }));
    expect(screen.queryByText(en("providerChangeFailed"))).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("textbox", { name: en("searchProviders") }));
  });

  it("leaves the Enter that confirms an IME candidate to the IME", async () => {
    const api = stubMain({ catalog: [entry("custom", { name: "Custom (OpenAI-compatible)", needsKey: false, editableBaseUrl: true, baseUrl: null })] });
    page();
    fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
    fireEvent.click(await screen.findByRole("button", { name: "Custom (OpenAI-compatible)" }));
    const field = screen.getByRole("textbox", { name: en("providerAddress") });
    fireEvent.change(field, { target: { value: "http://192.168.64.1:1234/v1" } });
    fireEvent.keyDown(field, { key: "Enter", keyCode: 229 });
    expect(api.add).not.toHaveBeenCalled();
    expect(screen.getByRole("textbox", { name: en("providerAddress") })).toBeTruthy();
  });

  it("adds a custom provider once when Enter is pressed again before the answer", async () => {
    const api = stubMain({ catalog: [entry("custom", { name: "Custom (OpenAI-compatible)", needsKey: false, editableBaseUrl: true, baseUrl: null })] });
    api.add.mockImplementation(() => new Promise<never>(() => {}));
    page();
    fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
    fireEvent.click(await screen.findByRole("button", { name: "Custom (OpenAI-compatible)" }));
    const field = screen.getByRole("textbox", { name: en("providerAddress") });
    fireEvent.change(field, { target: { value: "http://192.168.64.1:1234/v1" } });
    fireEvent.keyDown(field, { key: "Enter" });
    fireEvent.keyDown(field, { key: "Enter" });
    expect(api.add).toHaveBeenCalledTimes(1);
  });

  it("shows each provider's logo beside its name, on its row and in the Add list", async () => {
    stubMain({
      instances: [instance("openai")],
      catalog: [entry("openai"), entry("mistral", { name: "Mistral" })],
      servers: [{ type: "lmstudio", name: "LM Studio", port: 1234, baseUrl: "http://127.0.0.1:1234/v1", guessed: false, needsKey: false }],
    });
    const { container } = page();
    await screen.findByRole("button", { name: "LM Studio" });
    fireEvent.click(screen.getByRole("button", { name: en("addProvider") }));
    await screen.findByText("Mistral");
    const shown = [...container.querySelectorAll("[data-icon]")].map((icon) => (icon as HTMLElement).dataset.icon);
    expect(shown).toEqual(expect.arrayContaining(["openai", "lmstudio", "mistral"]));
  });

  it("lists the keyed providers with no heading, and offers a custom provider first", async () => {
    stubMain({ catalog: [entry("openai", { name: "OpenAI" }), entry("custom", { name: "Custom (OpenAI-compatible)", needsKey: false, editableBaseUrl: true })] });
    page();
    fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
    const list = (await screen.findByRole("button", { name: "OpenAI" })).closest("ul")!;
    expect(screen.queryByText(/api keys/i)).toBeNull();
    expect(within(list).getAllByRole("button").map((item) => item.textContent)).toEqual(["Custom (OpenAI-compatible)", "OpenAI"]);
  });

  it("marks a provider whose curated models grew with a new badge", async () => {
    stubMain({ instances: [instance("openai", { newModels: ["gpt-9"] })] });
    page();
    expect(await screen.findByText(en("newModelsBadge"))).toBeTruthy();
  });

  it("says why keyed providers cannot be switched on without a keystore", async () => {
    stubMain({ catalog: [entry("openai", { available: false }), entry("ollama", { kind: "local", needsKey: false })] });
    page();
    expect(await screen.findByText(en("noKeystoreProviders"))).toBeTruthy();
  });
});

describe("the Providers page opened for one provider", () => {
  const chosen = () => screen.getAllByRole("button").filter((button) => button.getAttribute("aria-current") || button.getAttribute("aria-expanded") === "true").map((button) => button.textContent);
  const opened = (id: number, provider: string) => <ProvidersPage engineModels={[]} request={{ id, target: { provider } }} t={en} />;

  it("shows that provider, and the next one asked for while it is open", async () => {
    const main = stubMain({
      instances: [instance("openai", { label: "OpenAI" }), instance("claude-1", { type: "claude", label: "Claude", kind: "account" })],
      catalog: [entry("openai"), entry("claude", { name: "Claude", kind: "account" })],
    });
    Object.assign(main, { accountStatus: async () => ({ success: true, status: { signedIn: false } }) });
    const view = render(opened(1, "openai"));
    await waitFor(() => expect(chosen().join()).toContain("OpenAI"));
    view.rerender(opened(2, "claude-1"));
    await waitFor(() => expect(chosen().join()).toContain("Claude"));
  });
});

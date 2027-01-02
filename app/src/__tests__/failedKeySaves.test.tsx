// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import ExtensionsPanel from "../extensions/ExtensionsPanel";
import ImportTab from "../extensions/ImportTab";
import RemoteServers from "../extensions/RemoteServers";
import ApiServerField from "../settings/ApiServerField";
import { ServiceKeyRow } from "../settings/GeneralPages";
import McpPanel from "../settings/McpPanel";
import ProvidersPage from "../settings/ProvidersPage";
import { SetAsideNotice } from "../settings/SetAsideNotice";
import { translations } from "../translations";
import type { McpServerConfig } from "../types";

/** A key or a sign-in that could not be saved, read or removed is said where the person changed it. */

const t = (key: string) => translations.en[key];
const NOT_REMOVED = "Draggy could not remove the saved key. Try again.";
const LOCKED = "Unlock your keyring, then try again.";
const LIST_UNREAD = "Draggy could not read the MCP settings. Try again.";
const UNREAD = "Draggy could not read the saved keys. Try again.";

const bridge = (api: unknown) => {
  (window as unknown as { draggy: unknown }).draggy = api;
};
const press = async (name: string | RegExp, role = "button") => {
  await act(async () => void fireEvent.click(screen.getByRole(role, { name })));
};
const confirmWith = async (label: string) => {
  await act(async () => void fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: label })));
};

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.useRealTimers();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

const composio = {
  id: "composio", name: "Composio", description: "Connect to apps", package: "composio-mcp", source: "registry", args: [],
  env: [
    { key: "KEY", label: "Key", secret: true, required: true },
    { key: "SECOND", label: "Second", secret: true, required: false },
  ],
};

async function mcpPanel(entry: Partial<McpServerConfig>, over: Record<string, unknown> = {}) {
  let config = { composio: { enabled: false, env: {}, arguments: {}, ...entry } };
  const api = {
    catalogue: vi.fn(async () => ({ success: true, servers: [composio] })),
    config: vi.fn(async () => ({ success: true, config })),
    running: vi.fn(async () => ({ success: true, servers: [] })),
    enabled: vi.fn(async () => ({ success: true, ids: [] })),
    setEnabled: vi.fn(async () => ({ success: true, ids: ["composio"] })),
    start: vi.fn(async () => ({ success: true, state: { id: "composio", status: "ready", tools: [] } })),
    stop: vi.fn(async () => ({ success: true })),
    save: vi.fn(async (): Promise<{ success: boolean; error?: string }> => ({ success: true })),
    forget: vi.fn(async (): Promise<{ success: boolean; error?: string; keyStays?: boolean }> => ({ success: true })),
    ...over,
  };
  bridge({ mcp: api });
  await act(async () => void render(<McpPanel t={t} />));
  return { api, nowSaved: (next: Partial<McpServerConfig>) => { config = { composio: { ...config.composio, keysUnread: undefined, ...next } }; } };
}
const configure = async () => {
  await press(/Actions for .*Composio/);
  await press(t("mcpConfigure"), "menuitem");
};
const type = async (label: string, value: string) => {
  const field = screen.getByLabelText(new RegExp(`^${label}`));
  fireEvent.change(field, { target: { value } });
  await act(async () => void fireEvent.blur(field));
};

it("shows a server's field that was not saved, until a later save works", async () => {
  const { api } = await mcpPanel({});
  api.save.mockResolvedValueOnce({ success: false, error: "Draggy could not save the secret." });
  await configure();

  await type("Key", "abc");
  expect(screen.getByRole("alert").textContent).toBe("Draggy could not save the secret.");
  expect(screen.getByLabelText<HTMLInputElement>(/^Key/).value).toBe("abc");

  await type("Key", "abcd");
  expect(screen.queryByRole("alert")).toBeNull();
});

it("does not switch a server on when that could not be saved", async () => {
  const { api } = await mcpPanel({ env: { KEY: "abc" } });
  api.save.mockResolvedValue({ success: false, error: "Draggy could not save the MCP settings." });

  await press("Composio", "switch");

  expect(screen.getByRole("alert").textContent).toBe("Draggy could not save the MCP settings.");
  expect(screen.getByRole("switch", { name: "Composio" }).getAttribute("aria-checked")).toBe("false");
  expect(api.setEnabled).not.toHaveBeenCalled();
  expect(api.start).not.toHaveBeenCalled();
});

it("switches a server back when it could not be switched on", async () => {
  const setEnabled = vi.fn(async () => ({ success: false, error: "Draggy could not save the MCP settings." }));
  const { api } = await mcpPanel({ env: { KEY: "abc" } }, { setEnabled });

  await press("Composio", "switch");

  expect(screen.getByRole("alert").textContent).toBe("Draggy could not save the MCP settings.");
  expect(screen.getByRole("switch", { name: "Composio" }).getAttribute("aria-checked")).toBe("false");
  expect(api.save).toHaveBeenLastCalledWith("composio", expect.objectContaining({ enabled: false }));
  expect(api.start).not.toHaveBeenCalled();
});

it("says that a server's keys could not be read, and shows them once a save got through", async () => {
  const { api, nowSaved } = await mcpPanel({ keysUnread: true });
  expect(screen.getByRole("alert").textContent).toBe(UNREAD);
  await configure();

  api.save.mockResolvedValueOnce({ success: false, error: UNREAD });
  await type("Second", "new");
  expect(screen.getByRole("alert").textContent).toBe(UNREAD);

  nowSaved({ env: { KEY: "old", SECOND: "newer" } });
  await type("Second", "newer");
  // The mark goes with the save, so the fields the form never showed are kept.
  expect(api.save).toHaveBeenLastCalledWith("composio", expect.objectContaining({ keysUnread: true, env: { SECOND: "newer" } }));
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.getByLabelText<HTMLInputElement>(/^Key/).value).toBe("old");
});

it("keeps a server whose keys could not be removed, and says so", async () => {
  const { api } = await mcpPanel({});
  api.forget.mockResolvedValueOnce({ success: false, error: NOT_REMOVED });

  await press(/Actions for .*Composio/);
  await press(t("delete"), "menuitem");
  await confirmWith(t("delete"));

  expect(screen.getByText("Composio")).toBeTruthy();
  expect(screen.getByRole("alert").textContent).toBe(NOT_REMOVED);
});

it("shows no server list while the saved one cannot be read, and shows it once it can be", async () => {
  const unread = { success: false, error: LIST_UNREAD };
  const config = vi.fn().mockResolvedValue({ ...unread, config: {} });
  const enabled = vi.fn().mockResolvedValue({ ...unread, ids: [] });
  const { api } = await mcpPanel({}, { config, enabled });

  expect(screen.getByRole("alert").textContent).toBe(LIST_UNREAD);
  expect(screen.queryByRole("switch")).toBeNull();
  // One of the two lists alone is not enough.
  config.mockResolvedValue({ success: true, config: { composio: { enabled: true, env: { KEY: "old" }, arguments: {} } } });
  await press(t("retry"));
  expect(screen.queryByRole("switch")).toBeNull();

  enabled.mockResolvedValue({ success: true, ids: ["composio"] });
  await press(t("retry"));
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.getByRole("switch", { name: "Composio" }).getAttribute("aria-checked")).toBe("true");
  expect(api.save).not.toHaveBeenCalled();
});

it("says that the remote servers could not be read instead of showing none", async () => {
  const docs = { enabled: true, env: {}, arguments: {}, url: "https://docs.example/mcp", name: "Docs" };
  const config = vi.fn().mockResolvedValue({ success: false, error: LIST_UNREAD, config: {} });
  bridge({
    mcp: {
      catalogue: async () => ({ success: true, servers: [] }), running: async () => ({ success: true, servers: [] }),
      enabled: async () => ({ success: true, ids: [] }), config,
    },
  });
  await act(async () => void render(<ExtensionsPanel t={t} />));
  await press(t("extensionRemote"), "tab");
  expect(screen.getByRole("alert").textContent).toBe(LIST_UNREAD);
  expect(screen.queryByText(t("noRemoteServers"))).toBeNull();
  expect(screen.queryByRole("button", { name: t("addRemoteServer") })).toBeNull();

  config.mockResolvedValue({ success: true, config: { docs } });
  await press(t("retry"));
  expect(screen.getByText("Docs")).toBeTruthy();
});

it("does not say that there is nothing to import when the servers here are not known", async () => {
  const scan = vi.fn().mockResolvedValueOnce({ success: false, error: LIST_UNREAD }).mockResolvedValue({ success: true, items: [] });
  bridge({ import: { scan } });
  await act(async () => void render(<ImportTab t={t} />));
  expect(screen.getByRole("alert").textContent).toBe(LIST_UNREAD);
  expect(screen.queryByText(t("importNothing"))).toBeNull();

  await press(t("refresh"));
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.getByText(t("importNothing"))).toBeTruthy();
});

it("lets a server go without its key only after a removal that failed", async () => {
  const { api } = await mcpPanel({});
  api.forget.mockResolvedValueOnce({ success: false, error: LOCKED, keyStays: true });

  await press(/Actions for .*Composio/);
  await press(t("delete"), "menuitem");
  expect(screen.queryByRole("button", { name: t("removeAnyway") })).toBeNull();
  await confirmWith(t("delete"));

  expect(api.forget).toHaveBeenLastCalledWith("composio", false);
  const offer = screen.getByRole("dialog");
  expect(offer.textContent).toContain(LOCKED);
  expect(offer.textContent).toContain(t("removeAnywayBody"));

  await confirmWith(t("removeAnyway"));
  expect(api.forget).toHaveBeenLastCalledWith("composio", true);
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
});

it("keeps a remote server when the offer to remove it anyway is turned down", async () => {
  const forget = vi.fn(async () => ({ success: false, error: LOCKED, keyStays: true }));
  bridge({ mcp: { forget } });
  const config = { docs: { enabled: true, env: {}, arguments: {}, url: "https://docs.example/mcp", name: "Docs" } };
  render(<RemoteServers config={config} enabled={[]} t={t} onChanged={() => {}} />);

  await press(/Actions for .*Docs/);
  await press(t("delete"), "menuitem");
  await confirmWith(t("delete"));
  expect(screen.getByRole("dialog").textContent).toContain(LOCKED);
  await act(async () => void fireEvent.click(within(screen.getByRole("dialog")).getAllByRole("button", { name: t("cancel") }).at(-1)!));

  expect(forget).toHaveBeenCalledTimes(1);
  expect(screen.getByRole("alert").textContent).toBe(LOCKED);
});

it("says that a remote sign-in is lost on closing, or could not be removed", async () => {
  bridge({ mcp: { reach: async () => ({ success: true }), signOut: async () => ({ success: false, error: NOT_REMOVED }) } });
  const config = { docs: { enabled: true, env: {}, arguments: {}, url: "https://docs.example/mcp", name: "Docs", signInUnsaved: true } };
  render(<RemoteServers config={config} enabled={["docs"]} t={t} onChanged={() => {}} />);
  expect(screen.getByText(t("mcpSignInUnsaved"))).toBeTruthy();

  await press(/Actions for .*Docs/);
  await press(t("signOut"), "menuitem");

  expect(screen.getByRole("alert").textContent).toBe(NOT_REMOVED);
});

it("says when a search key was not removed, and when a new one lasts only for this run", async () => {
  const setServiceKey = vi.fn()
    .mockResolvedValueOnce({ success: false, kept: false, error: NOT_REMOVED })
    .mockResolvedValueOnce({ success: true, kept: false })
    .mockResolvedValueOnce({ success: true, kept: true });
  bridge({ serviceKeyStatus: async () => ({ hasKey: true, keystore: true }), setServiceKey });
  await act(async () => void render(<ServiceKeyRow id="github" label="GitHub token" t={t} />));

  await press(t("remove"));
  await confirmWith(t("remove"));
  expect(screen.getByText(NOT_REMOVED)).toBeTruthy();

  const save = async () => {
    await act(async () => void fireEvent.change(screen.getByLabelText("GitHub token"), { target: { value: "ghp" } }));
    await act(async () => void fireEvent.blur(screen.getByLabelText("GitHub token")));
  };
  await save();
  expect(screen.getByText(t("searchKeyThisRun"))).toBeTruthy();
  await save();
  expect(screen.queryByText(t("searchKeyThisRun"))).toBeNull();
});

it("says when a provider's key is still stored, and removes the provider anyway when told to", async () => {
  const openai = {
    id: "openai", type: "openai", label: "OpenAI", name: "OpenAI", kind: "cloud", protocol: "openai", baseUrl: "https://api.example.com/v1", enabled: true,
    pinnedModels: [], promptProfile: "auto", modelOverrides: {}, hasKey: true, keyHint: "1234", needsKey: true, newModels: [],
  };
  const remove = vi.fn()
    .mockResolvedValueOnce({ success: false, error: { kind: "provider-unknown-error", message: LOCKED, keyStays: true } })
    .mockResolvedValueOnce({ success: true });
  bridge({
    providers: {
      catalog: async () => [{ id: "openai", name: "OpenAI", kind: "cloud", protocol: "openai", keyUrl: null, needsKey: true, available: true, baseUrl: null, editableBaseUrl: false }],
      list: async () => [openai], scan: async () => ({ success: true, servers: [], checked: 0 }), onScanProgress: () => () => {},
      models: async () => ({ success: true, models: [] }),
      remove,
    },
  });
  await act(async () => void render(<ProvidersPage engineModels={[]} t={t} />));
  await press("OpenAI");
  await act(async () => void fireEvent.click(screen.getAllByRole("button", { name: t("remove") }).at(-1)!));
  await confirmWith(t("remove"));

  expect(screen.getByText(LOCKED)).toBeTruthy();
  expect(remove).toHaveBeenLastCalledWith("openai", false);
  await confirmWith(t("removeAnyway"));
  expect(remove).toHaveBeenLastCalledWith("openai", true);
  expect(screen.queryByText(LOCKED)).toBeNull();
});

it("says that the providers could not be read instead of showing none", async () => {
  const ollama = {
    id: "ollama", type: "ollama", label: "My server", name: "Ollama", kind: "local", protocol: "ollama", baseUrl: "http://127.0.0.1:11434", enabled: false,
    pinnedModels: [], promptProfile: "auto", modelOverrides: {}, hasKey: false, keyHint: "", needsKey: false, newModels: [],
  };
  const list = vi.fn().mockRejectedValue("Draggy could not read your providers. Try again.");
  bridge({
    providers: {
      catalog: async () => [], list, scan: async () => ({ success: true, servers: [], checked: 0 }), onScanProgress: () => () => {},
      models: async () => ({ success: true, models: [] }),
    },
  });
  await act(async () => void render(<ProvidersPage engineModels={[]} t={t} />));
  expect(screen.getByRole("alert").textContent).toBe(t("backendProvidersUnread"));

  list.mockResolvedValue([ollama]);
  await press(t("retry"));
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.getAllByText("My server").length).toBeGreaterThan(0);
});

it("says where a damaged list is kept, until that is dismissed", async () => {
  const setAside = vi.fn(async () => ({ providers: ["/data/providers.json.unreadable-1"], mcp: [] as string[] }));
  bridge({ db: { setAside } });
  const show = async (list: "providers" | "mcp") => {
    cleanup();
    await act(async () => void render(<SetAsideNotice list={list} t={t} />));
    return screen.queryByRole("status")?.textContent;
  };

  expect(await show("mcp")).toBeUndefined();
  expect(await show("providers")).toContain("/data/providers.json.unreadable-1");
  await press(t("dismiss"));
  expect(screen.queryByRole("status")).toBeNull();
  expect(await show("providers")).toBeUndefined();

  setAside.mockResolvedValue({ providers: ["/data/providers.json.unreadable-2"], mcp: [] });
  expect(await show("providers")).toContain("unreadable-2");
});

const apiStatus = (over: object) => ({
  success: true, enabled: true, port: 11500, mode: "agent", running: true, baseUrl: "http://127.0.0.1:11500/v1", key: "k", error: null,
  settings: {
    maxParallel: 1, queueWaitSecs: 0, requestTimeoutSecs: 60, maxBodyMb: 4, defaultModel: "", aliases: {}, listCloudModels: false, agentWebTools: false,
    systemPrompt: "", sendReasoning: false, sampling: {}, extraEngineArgs: "", allowedOrigins: [], ollamaNoKey: false, logRequests: false, logSize: 50,
  },
  ...over,
});

it("shows the API server as running once its own later try worked", async () => {
  vi.useFakeTimers();
  const status = vi.fn().mockResolvedValueOnce(apiStatus({ running: false, key: "", error: UNREAD })).mockResolvedValue(apiStatus({}));
  bridge({ apiServer: { status, log: async () => [] } });
  await act(async () => void render(<ApiServerField t={t} />));
  expect(screen.getByText(new RegExp(UNREAD))).toBeTruthy();

  await act(async () => void (await vi.advanceTimersByTimeAsync(5000)));
  expect(screen.getByText(t("apiServerListening"))).toBeTruthy();

  await act(async () => void (await vi.advanceTimersByTimeAsync(20_000)));
  expect(status).toHaveBeenCalledTimes(2);
});

it("says when a new API key could not take the old one's place", async () => {
  bridge({
    apiServer: {
      status: async () => apiStatus({}), log: async () => [],
      regenerateKey: async () => apiStatus({ keyError: "The key could not be stored." }),
    },
  });
  await act(async () => void render(<ApiServerField t={t} />));

  await press(t("apiServerNewKey"));

  expect(screen.getByText(t("backendKeyNotStored"))).toBeTruthy();
});

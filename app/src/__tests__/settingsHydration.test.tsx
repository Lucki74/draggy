// @vitest-environment jsdom
import { afterEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { defaultSettings } from "../app/settings";
import { SETTINGS_KEY } from "../storage";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";

// The backend is picked when storage.ts loads, so each test loads it after the stub.
async function freshUseSettings() {
  vi.resetModules();
  return (await import("../app/settings")).useSettings;
}

function stubDb(stored: string | null) {
  const set = vi.fn(async () => ({ success: true }));
  const get = vi.fn(async () => ({ success: true, value: stored }));
  (window as unknown as { draggy: unknown }).draggy = {
    db: { get, set },
    setSearchConfig: vi.fn(async () => ({ success: true })),
    updater: { configure: vi.fn(async () => undefined) },
  };
  return { get, set };
}

afterEach(() => {
  cleanup();
  localStorage.clear();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("settings with an empty localStorage", () => {
  it("takes the copy in sqlite and never saves the defaults over it", async () => {
    const saved = { ...defaultSettings, modelName: "kept.gguf", accent: "orange", metricsChosen: true, showMetrics: true };
    const { set } = stubDb(JSON.stringify(saved));
    const useSettings = await freshUseSettings();
    const { result } = renderHook(() => useSettings(false));
    await waitFor(() => expect(result.current[0].modelName).toBe("kept.gguf"));
    expect(result.current[0].showMetrics).toBe(true);
    for (const [, value] of set.mock.calls as unknown as [string, string][]) {
      expect(JSON.parse(value).modelName).toBe("kept.gguf");
    }
    expect(JSON.parse(localStorage.getItem(SETTINGS_KEY)!).modelName).toBe("kept.gguf");
  });

  it("moves the old default Max to Auto in the copy from sqlite too", async () => {
    stubDb(JSON.stringify({ ...defaultSettings, knowsAuto: undefined, effort: "max", defaultEffort: "max", codeEffort: "low", codeDefaultEffort: "max", newChatStart: "defaults" }));
    const useSettings = await freshUseSettings();
    const { result } = renderHook(() => useSettings(false));
    await waitFor(() => expect(result.current[0].codeEffort).toBe("low"));
    expect(result.current[0]).toMatchObject({ effort: "auto", defaultEffort: "auto", codeDefaultEffort: "low", newChatStart: "last" });
  });

  it("leaves a Max picked since then alone", async () => {
    stubDb(JSON.stringify({ ...defaultSettings, modelName: "kept.gguf", effort: "max", defaultEffort: "max", newChatStart: "defaults" }));
    const useSettings = await freshUseSettings();
    const { result } = renderHook(() => useSettings(false));
    await waitFor(() => expect(result.current[0].modelName).toBe("kept.gguf"));
    expect(result.current[0]).toMatchObject({ effort: "max", defaultEffort: "max", newChatStart: "defaults" });
  });

  it("saves the defaults on a real first run", async () => {
    const { set } = stubDb(null);
    const useSettings = await freshUseSettings();
    renderHook(() => useSettings(false));
    await waitFor(() => expect(set).toHaveBeenCalledWith(SETTINGS_KEY, expect.any(String)));
  });
});

describe("settings that could not be read", () => {
  const saved = JSON.stringify({ ...defaultSettings, modelName: "kept.gguf", metricsChosen: true });
  const refused = { success: false, error: "database is locked" };

  async function openWith(get: () => Promise<{ success: boolean; value?: string | null; error?: string }>) {
    vi.useFakeTimers();
    onTestFinished(() => void vi.useRealTimers());
    const { set } = stubDb(null);
    (window.draggy!.db as unknown as { get: unknown }).get = get;
    const useSettings = await freshUseSettings();
    const { result } = renderHook(() => useSettings(false));
    await act(async () => void (await vi.advanceTimersByTimeAsync(0)));
    return { result, set };
  }

  function expectNoDefaultsSaved(set: ReturnType<typeof stubDb>["set"]) {
    for (const [, value] of set.mock.calls as unknown as [string, string][]) expect(JSON.parse(value).modelName).toBe("kept.gguf");
  }

  it("are read again, and nothing is saved over them until then", async () => {
    const get = vi.fn(async (): Promise<{ success: boolean; value?: string; error?: string }> => ({ success: true, value: saved }));
    get.mockResolvedValueOnce(refused).mockRejectedValueOnce(new Error("closed"));
    const { result, set } = await openWith(get);
    expect(result.current[5]).toBe("closed");
    await act(async () => result.current[1]((current) => ({ ...current, accent: "orange" })));
    expect(set).not.toHaveBeenCalled();
    expect(localStorage.getItem(SETTINGS_KEY)).toBeNull();

    await act(async () => void (await vi.advanceTimersByTimeAsync(30_000)));
    expect(get).toHaveBeenCalledTimes(3);
    expect(result.current[0].modelName).toBe("kept.gguf");
    expect(result.current[5]).toBeNull();
    expectNoDefaultsSaved(set);
  });

  it("are never saved over when no read works, and the app opens on the defaults only when told to", async () => {
    const { result, set } = await openWith(async () => refused);
    await act(async () => void (await vi.advanceTimersByTimeAsync(60_000)));
    expect(result.current[2]).toBe(false);
    expect(result.current[5]).toBe("closed");
    act(() => result.current[6]());
    expect(result.current[2]).toBe(true);
    await act(async () => void (await vi.advanceTimersByTimeAsync(60_000)));
    expect(result.current[5]).toBe("defaults");
    expect(set).not.toHaveBeenCalled();
  });

  it.each(["{\"theme\":", "[]", "null", "\"dark\""])("in the window's own copy (%s) come from the database", async (damaged) => {
    localStorage.setItem(SETTINGS_KEY, damaged);
    const { result, set } = await openWith(async () => ({ success: true, value: saved }));
    expect(result.current[0].modelName).toBe("kept.gguf");
    expectNoDefaultsSaved(set);
  });

  it("keep the app shut until they are read or the person opens it anyway", async () => {
    installFakeDraggyApi();
    onTestFinished(clearFakeDraggyApi);
    Object.assign(window.draggy!.db!, { get: async () => refused });
    vi.resetModules();
    const App = (await import("../App")).default;
    render(<App />);

    const said = await screen.findByText(translations.en.settingsNotRead, undefined, FIRST_LOAD);
    expect(screen.queryByRole("button", { name: /right sidebar$/ })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: translations.en.openOnDefaults }));
    await screen.findByRole("button", { name: /right sidebar$/ }, FIRST_LOAD);
    expect(said.isConnected).toBe(false);
  }, 30_000);

  it("keep the app shut also when the start names a model before they are read", async () => {
    installFakeDraggyApi();
    onTestFinished(clearFakeDraggyApi);
    let name: (model: string) => void = () => {};
    Object.assign(window.draggy!, { onBootModel: (listener: typeof name) => ((name = listener), () => {}) });
    Object.assign(window.draggy!.db!, { get: () => new Promise(() => {}) });
    vi.resetModules();
    const App = (await import("../App")).default;
    render(<App />);

    await act(async () => name("booted.gguf"));
    await act(async () => void (await new Promise((resolve) => setTimeout(resolve, 50))));

    expect(screen.queryByRole("button", { name: /sidebar$/ })).toBeNull();
  }, 30_000);

  it("are taken from the database also while the window's own storage is full", async () => {
    const refuse = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("full", "QuotaExceededError");
    });
    onTestFinished(() => refuse.mockRestore());
    const { result, set } = await openWith(async () => ({ success: true, value: saved }));
    expect(result.current[0].modelName).toBe("kept.gguf");
    expectNoDefaultsSaved(set);
  });
});

describe("while the app is open on the defaults", () => {
  it("no request of another program is answered", async () => {
    const handlers: Record<string, (request: object) => void> = {};
    const keep = (name: string) => (listener: (request: object) => void) => ((handlers[name] = listener), () => {});
    const apiServer = { onRequest: keep("request"), onPrepare: keep("prepare"), onAbort: keep("abort"), ready: vi.fn(), failed: vi.fn(), prepared: vi.fn(), done: vi.fn() };
    installFakeDraggyApi();
    onTestFinished(clearFakeDraggyApi);
    Object.assign(window.draggy!, { apiServer });
    vi.resetModules();
    const { useApiBridge } = await import("../api/useApiBridge");
    renderHook(() => useApiBridge({ model: "gemma", settings: defaultSettings, settingsUnread: true, t: (key) => key }));

    handlers.request({ id: "a", request: { messages: [{ role: "user", content: "hi" }] }, defaultModel: "", webTools: true });
    handlers.prepare({ id: "b", model: "gemma", defaultModel: "" });

    await waitFor(() => expect(apiServer.failed).toHaveBeenCalledWith("a", "settingsUnreadRefusal"));
    await waitFor(() => expect(apiServer.prepared).toHaveBeenCalledWith("b", "", "settingsUnreadRefusal"));
    expect(apiServer.done).not.toHaveBeenCalled();
  });
});

describe("damaged settings", () => {
  it("are said once as the app opens, because the permission rules went with them", async () => {
    const file = "/data/settings.json.unreadable-1";
    const open = async () => {
      installFakeDraggyApi();
      Object.assign(window.draggy!.db!, {
        get: async () => ({ success: true, value: null }),
        setAside: async () => ({ providers: [], mcp: [], settings: [file] }),
      });
      vi.resetModules();
      const App = (await import("../App")).default;
      render(<App />);
      await screen.findByRole("button", { name: /right sidebar$/ }, FIRST_LOAD);
    };
    onTestFinished(clearFakeDraggyApi);
    await open();
    const dialog = await screen.findByRole("dialog", { name: translations.en.settingsSetAsideTitle });
    expect(dialog.textContent).toContain(file);
    fireEvent.click(screen.getByRole("button", { name: translations.en.onbContinue }));
    expect(screen.queryByRole("dialog")).toBeNull();

    cleanup();
    await open();
    await act(async () => void (await new Promise((resolve) => setTimeout(resolve, 50))));
    expect(screen.queryByRole("dialog")).toBeNull();
  }, 60_000);
});

describe("settings that cannot be saved", () => {
  async function openWith(set: () => Promise<unknown>) {
    const saved = JSON.stringify({ ...defaultSettings, metricsChosen: true });
    localStorage.setItem(SETTINGS_KEY, saved);
    stubDb(saved);
    (window.draggy!.db as unknown as { set: unknown }).set = set;
    const useSettings = await freshUseSettings();
    return renderHook(() => useSettings(false)).result;
  }

  it("says why, once, and again only after a save has worked", async () => {
    let refusal: string | null = "disk is full";
    const result = await openWith(async () => (refusal ? { success: false, error: refusal } : { success: true }));
    await waitFor(() => expect(result.current[3]).toBe("disk is full"));

    act(() => result.current[4]());
    await act(async () => result.current[1]((current) => ({ ...current, accent: "orange" })));
    expect(result.current[3]).toBeNull();

    refusal = null;
    await act(async () => result.current[1]((current) => ({ ...current, accent: "green" })));
    refusal = "database is locked";
    await act(async () => result.current[1]((current) => ({ ...current, accent: "blue" })));
    expect(result.current[3]).toBe("database is locked");
  });

  it("says so when only the window's own copy was refused, since the app starts from that one", async () => {
    const result = await openWith(async () => ({ success: true }));
    const refuse = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("full", "QuotaExceededError");
    });
    onTestFinished(() => refuse.mockRestore());
    await act(async () => result.current[1]((current) => ({ ...current, accent: "orange" })));
    expect(result.current[3]).toBe("the window's own storage is full");
  });
});

// @vitest-environment jsdom
import { afterEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { defaultSettings } from "../app/settings";
import { SETTINGS_KEY } from "../storage";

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

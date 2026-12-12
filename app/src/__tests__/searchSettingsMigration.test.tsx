// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { defaultSettings, loadSettings } from "../app/settings";
import { WebSearchPage } from "../settings/GeneralPages";
import { SETTINGS_KEY } from "../storage";
import { translations } from "../translations";
import { safeJsonParse } from "../utils";

/** Search is keyless now: a saved Brave Search API or SearXNG setup runs the automatic engines,
 * and someone who had a SearXNG address is told once. */

const en = (key: string) => translations.en[key as keyof typeof translations.en] ?? key;

afterEach(() => {
  cleanup();
  localStorage.clear();
});

const saved = () => safeJsonParse<Record<string, unknown>>(localStorage.getItem(SETTINGS_KEY) ?? "") ?? {};

describe("retired search settings", () => {
  it.each(["brave", "searxng"])("a saved %s choice becomes auto and is written back", (provider) => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ searchProvider: provider }));
    expect(loadSettings().searchProvider).toBe("auto");
    expect(saved().searchProvider).toBe("auto");
  });

  it("keeps a keyless choice", () => {
    for (const provider of ["bing", "mojeek", "duckduckgo"]) {
      localStorage.setItem(SETTINGS_KEY, JSON.stringify({ searchProvider: provider }));
      expect(loadSettings().searchProvider).toBe(provider);
    }
  });

  it("drops a SearXNG address and the Brave key, and flags the notice only for a set address", () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ searxngUrl: " http://localhost:8080 ", braveApiKey: "BSA-old" }));
    const loaded = loadSettings();
    expect(loaded.searxngRemoved).toBe(true);
    expect("searxngUrl" in loaded).toBe(false);
    expect("braveApiKey" in loaded).toBe(false);
    expect("searxngUrl" in saved()).toBe(false);
    expect("braveApiKey" in saved()).toBe(false);

    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ searxngUrl: "" }));
    expect(loadSettings().searxngRemoved).toBeUndefined();
  });

  it("shows the notice once: a dismissed notice stays dismissed on the next load", () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ searxngUrl: "http://localhost:8080" }));
    const first = loadSettings();
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ ...first, searxngRemoved: false }));
    expect(loadSettings().searxngRemoved).toBe(false);
  });

  it("the web search page shows the notice until it is dismissed", () => {
    const onUpdate = vi.fn();
    render(<WebSearchPage settings={{ ...defaultSettings, searxngRemoved: true }} onUpdate={onUpdate} t={en} />);
    expect(screen.getByText(en("searxngRemoved"))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: en("dismiss") }));
    expect(onUpdate).toHaveBeenCalledWith({ searxngRemoved: false });
    cleanup();
    render(<WebSearchPage settings={defaultSettings} onUpdate={onUpdate} t={en} />);
    expect(screen.queryByText(en("searxngRemoved"))).toBeNull();
  });
});

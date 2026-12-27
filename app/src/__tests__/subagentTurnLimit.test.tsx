// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { CodePreferencesPage } from "../settings/CodePages";
import type { ModelManager } from "../settings/useModelManager";
import { defaultSettings, loadSettings } from "../app/settings";
import { SETTINGS_KEY } from "../storage";
import { subagentTurnCap } from "../tools/subagent";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

const t = (key: string) => translations.en[key] || key;
const manager = { installed: [], loaded: [], pulls: [] } as unknown as ModelManager;

beforeEach(() => installFakeDraggyApi());

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
  localStorage.clear();
});

/** Loads settings saved by an earlier build, as their raw stored object. */
function loadSaved(saved: Record<string, unknown>) {
  localStorage.setItem(SETTINGS_KEY, JSON.stringify(saved));
  return loadSettings();
}

describe("child runs per turn", () => {
  it("has no limit on a new install", () => {
    expect(subagentTurnCap(loadSettings().subagentTurnLimit)).toBe(Infinity);
  });

  it("has no limit for settings saved on the old default of 8", () => {
    expect(subagentTurnCap(loadSaved({ theme: "dark", subagentMaxPerTurn: 8 }).subagentTurnLimit)).toBe(Infinity);
    expect(subagentTurnCap(loadSaved({ theme: "dark" }).subagentTurnLimit)).toBe(Infinity);
  });

  it("keeps a number chosen before, and one chosen now", () => {
    expect(loadSaved({ subagentMaxPerTurn: 16 }).subagentTurnLimit).toBe(16);
    expect(loadSaved({ subagentMaxPerTurn: 16, subagentTurnLimit: 8 }).subagentTurnLimit).toBe(8);
    expect(loadSaved({ subagentMaxPerTurn: 16, subagentTurnLimit: null }).subagentTurnLimit).toBe(null);
  });

  it("shows No limit and saves the choice", () => {
    const onUpdate = vi.fn();
    const { rerender } = render(<CodePreferencesPage settings={defaultSettings} onUpdate={onUpdate} manager={manager} chatModel="" t={t} />);
    const select = screen.getByRole("combobox", { name: t("subagentMaxPerTurn") });
    expect(select.textContent).toBe(t("noLimit"));

    fireEvent.click(select);
    fireEvent.click(screen.getByRole("option", { name: "16" }));
    expect(onUpdate).toHaveBeenLastCalledWith({ subagentTurnLimit: 16 });

    rerender(<CodePreferencesPage settings={{ ...defaultSettings, subagentTurnLimit: 16 }} onUpdate={onUpdate} manager={manager} chatModel="" t={t} />);
    expect(screen.getByRole("combobox", { name: t("subagentMaxPerTurn") }).textContent).toBe("16");
    fireEvent.click(screen.getByRole("combobox", { name: t("subagentMaxPerTurn") }));
    fireEvent.click(screen.getByRole("option", { name: t("noLimit") }));
    expect(onUpdate).toHaveBeenLastCalledWith({ subagentTurnLimit: null });
  });
});

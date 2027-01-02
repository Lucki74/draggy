// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import ModelsPage from "../settings/ModelsPage";
import { CodePreferencesPage } from "../settings/CodePages";
import type { ModelManager } from "../settings/useModelManager";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

const t = (key: string) => translations.en[key] || key;

const manager: ModelManager = {
  installed: [],
  unfinished: [],
  loaded: [],
  refresh: vi.fn(),
  pulls: [],
  startPull: vi.fn(async () => true),
  cancelPull: vi.fn(),
  removeUnfinished: vi.fn(async () => undefined),
  remove: vi.fn(async () => true),
  unload: vi.fn(async () => undefined),
  error: "",
  vram: 0,
  unifiedMemory: false,
};

beforeEach(() => {
  installFakeDraggyApi();
  (window as unknown as { draggy: Record<string, unknown> }).draggy.searchModels = async () => ({ success: true, models: [] });
});

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
});

describe("model role pickers", () => {
  it("shows both role rows with the same-as-chat choice when no role is set", () => {
    const onUpdate = vi.fn();
    render(<ModelsPage manager={manager} settings={defaultSettings} chatModel="" onUpdate={onUpdate} t={t} />);
    expect(screen.getByText(t("modelRoles"))).toBeTruthy();
    expect(screen.getByText(t("planModel"))).toBeTruthy();
    expect(screen.getByText(t("summaryModel"))).toBeTruthy();
    expect(screen.getByText(t("planModelHint"))).toBeTruthy();
    expect(screen.getAllByText(t("sameAsActiveModel")).length).toBeGreaterThan(0);
    expect(onUpdate).not.toHaveBeenCalled();
  });

  it("renders with a saved role model without changing settings", () => {
    const onUpdate = vi.fn();
    const settings = { ...defaultSettings, planModel: "plan:8b", summaryModel: "sum:3b" };
    render(<ModelsPage manager={manager} settings={settings} chatModel="chat:7b" onUpdate={onUpdate} t={t} />);
    expect(screen.getByText(t("summaryModelHint"))).toBeTruthy();
    expect(onUpdate).not.toHaveBeenCalled();
  });

  it("keeps a saved role model that is gone visible as unavailable", () => {
    const settings = { ...defaultSettings, planModel: "gone:1b" };
    render(<ModelsPage manager={manager} settings={settings} chatModel="chat:7b" onUpdate={vi.fn()} t={t} />);
    expect(screen.getByText("gone:1b (unavailable)")).toBeTruthy();
  });

  it("lists no local model for summaries, showing a saved one as unavailable", () => {
    const local = { ...manager, installed: ["local:7b", "small:1b"].map((name) => ({ name, capabilities: ["completion"] })) } as unknown as ModelManager;
    render(<ModelsPage manager={local} settings={{ ...defaultSettings, summaryModel: "small:1b" }} chatModel="chat:7b" onUpdate={vi.fn()} t={t} />);
    const names = (label: string) => {
      fireEvent.click(screen.getByRole("combobox", { name: new RegExp(`^${t(label)}`) }));
      const found = screen.getAllByRole("option").map((option) => option.textContent);
      fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
      return found.join("|");
    };
    expect(names("summaryModel")).toBe(`${t("sameAsActiveModel")}|small:1b (unavailable)`);
    expect(names("planModel")).toContain("local:7b");
  });

  it("lists no local model for a subagent tier, showing a saved one as unavailable", () => {
    const local = { ...manager, installed: [{ name: "local:7b", capabilities: ["completion"] }] } as unknown as ModelManager;
    const settings = { ...defaultSettings, subagentModelWeak: "local:7b" };
    render(<CodePreferencesPage manager={local} settings={settings} chatModel="chat:7b" onUpdate={vi.fn()} t={t} />);
    expect(screen.getByText(t("subagentModelsHint"))).toBeTruthy();
    expect(screen.getByText("local:7b (unavailable)")).toBeTruthy();
  });
});

// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import ModelsPage from "../settings/ModelsPage";
import type { ModelManager } from "../settings/useModelManager";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

const t = (key: string) => translations.en[key] || key;

const manager: ModelManager = {
  installed: [],
  loaded: [],
  refresh: vi.fn(),
  pulls: [],
  startPull: vi.fn(async () => true),
  cancelPull: vi.fn(),
  remove: vi.fn(async () => true),
  unload: vi.fn(async () => undefined),
  error: "",
  vram: 0,
  unifiedMemory: false,
};

beforeEach(() => installFakeDraggyApi());

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
});

const open = (providers: unknown[], model: string, onUpdate = vi.fn()) => {
  (window as unknown as { draggy: Record<string, unknown> }).draggy.images = { cloudModels: async () => ({ providers }) };
  const settings = { ...defaultSettings, imageModel: { source: "cloud" as const, provider: "together", model } };
  render(<ModelsPage manager={manager} settings={settings} chatModel="" onUpdate={onUpdate} t={t} />);
  return onUpdate;
};

it("says a saved image model is gone and still lets the reader pick Automatic", async () => {
  const onUpdate = open([], "black-forest-labs/FLUX.2-pro");
  expect(await screen.findByText(/^black-forest-labs\/FLUX\.2-pro is no longer available\. Pick another image model/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Image model" }));
  fireEvent.click(screen.getByRole("option", { name: "Automatic" }));
  expect(onUpdate).toHaveBeenCalledWith({ imageModel: { source: "local", model: "" } });
});

it("says nothing about a saved image model its provider still offers", async () => {
  open([{ id: "together", name: "Together AI", models: ["a-model"] }], "a-model");
  fireEvent.click(await screen.findByRole("button", { name: "Image model" }));
  expect(await screen.findByText("Together AI")).toBeTruthy();
  expect(screen.queryByText(/no longer available/)).toBeNull();
});

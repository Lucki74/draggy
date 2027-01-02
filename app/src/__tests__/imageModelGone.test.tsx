// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import ModelsPage from "../settings/ModelsPage";
import type { CloudImageList } from "../images/cloudImageOptions";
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
  remove: vi.fn(async () => true),
  removeUnfinished: vi.fn(async () => undefined),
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

const OPENAI = { id: "openai", name: "OpenAI" };

const open = (list: CloudImageList, provider: string, model: string) => {
  const onUpdate = vi.fn();
  (window as unknown as { draggy: Record<string, unknown> }).draggy.images = { cloudModels: async () => list };
  const settings = { ...defaultSettings, imageModel: { source: "cloud" as const, provider, model } };
  render(<ModelsPage manager={manager} settings={settings} chatModel="" onUpdate={onUpdate} t={t} />);
  return onUpdate;
};

it("says a saved image model is gone when its provider makes no pictures, and still lets the reader pick Automatic", async () => {
  const onUpdate = open({ providers: [], unconnected: [OPENAI] }, "together", "black-forest-labs/FLUX.2-pro");
  expect(await screen.findByText(/^black-forest-labs\/FLUX\.2-pro is no longer available\. Pick another image model/)).toBeTruthy();
  expect(screen.getByRole("combobox", { name: "Image model" }).textContent).toBe("black-forest-labs/FLUX.2-pro");
  fireEvent.click(screen.getByRole("combobox", { name: "Image model" }));
  fireEvent.click(screen.getByRole("option", { name: "Automatic" }));
  expect(onUpdate).toHaveBeenCalledWith({ imageModel: { source: "local", model: "" } });
});

it("asks for the key when only that is missing", async () => {
  open({ providers: [], unconnected: [OPENAI] }, "openai", "gpt-image-2.6-flare");
  expect(await screen.findByText(/^Draggy can't find a key for OpenAI\..* to use gpt-image-2\.6-flare\.$/)).toBeTruthy();
  expect(screen.queryByText(/no longer available/)).toBeNull();
});

it("says a saved image model is gone when its connected provider lacks it", async () => {
  open({ providers: [{ ...OPENAI, models: ["gpt-image-2.6-flare"] }], unconnected: [] }, "openai", "old");
  expect(await screen.findByText(/^old is no longer available\./)).toBeTruthy();
});

it("says nothing about a saved image model its provider still offers", async () => {
  open({ providers: [{ ...OPENAI, models: ["a-model"] }], unconnected: [] }, "openai", "a-model");
  fireEvent.click(await screen.findByRole("combobox", { name: "Image model" }));
  expect(await screen.findByText("OpenAI")).toBeTruthy();
  expect(screen.queryByText(/no longer available|find a key/)).toBeNull();
});

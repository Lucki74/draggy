// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import ModelsPage from "../settings/ModelsPage";
import type { ModelManager } from "../settings/useModelManager";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

const t = (key: string) => translations.en[key] || key;
const NOTICE = "Making images on this Mac needs macOS 15 or newer. Image models from a provider work.";

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
});

/** The Models page on a computer whose image engine needs `needsMacos`, with the one size of `name` picked. */
async function pickFrom(needsMacos: number | null, name: string, capability: string) {
  installFakeDraggyApi();
  const api = (window as unknown as { draggy: { sd: { status: () => Promise<object> }; searchModels: unknown } }).draggy;
  const usual = await api.sd.status();
  api.sd.status = async () => ({ ...usual, needsMacos, runners: needsMacos ? [] : ["metal"] });
  api.searchModels = async () => ({
    success: true,
    models: [{ name, repo: `someone/${name}-GGUF`, description: "", capabilities: [capability], sizes: ["Q4_K_M"] }],
  });
  const startPull = vi.fn(async () => true);
  const manager = { installed: [], unfinished: [], loaded: [], pulls: [], startPull, error: "", vram: 16, ram: 16, unifiedMemory: true } as unknown as ModelManager;
  render(<ModelsPage manager={manager} settings={defaultSettings} chatModel="" onUpdate={vi.fn()} t={t} />);
  fireEvent.click(await screen.findByRole("button", { name: new RegExp(name) }, { timeout: 3000 }));
  fireEvent.click(await screen.findByRole("button", { name: t("download") }));
  return startPull;
}

it("says which macOS the image engine needs, and downloads no image model without it", async () => {
  const startPull = await pickFrom(15, "FLUX", "image-generation");
  expect(startPull).not.toHaveBeenCalled();
  expect(screen.getByRole("alert").textContent).toBe(NOTICE);
  expect(screen.getAllByText(NOTICE)).toHaveLength(2);
});

it("still downloads a chat model there", async () => {
  const startPull = await pickFrom(15, "Llama-3", "completion");
  expect(startPull).toHaveBeenCalledTimes(1);
  expect(screen.queryByRole("alert")).toBeNull();
});

it("downloads an image model where the engine can start, and says nothing", async () => {
  const startPull = await pickFrom(null, "FLUX", "image-generation");
  expect(startPull).toHaveBeenCalledTimes(1);
  expect(screen.queryByText(NOTICE)).toBeNull();
});

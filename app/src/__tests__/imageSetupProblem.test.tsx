// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { useImageEngine } from "../images/useImageEngine";
import ModelsPage from "../settings/ModelsPage";
import type { ModelManager } from "../settings/useModelManager";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

const t = (key: string) => translations.en[key] || key;

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
});

/** The app around the page, which starts the setup before anyone opens the settings. */
function App() {
  useImageEngine();
  return null;
}

it("shows on the Models page why the image engine could not be set up", async () => {
  installFakeDraggyApi();
  const { sd } = (window as unknown as { draggy: { sd: { status: () => Promise<object>; setupEngine: unknown } } }).draggy;
  const usual = await sd.status();
  const model = { id: "sd15-q4", name: "Stable Diffusion 1.5", variant: "Q4_0", installed: true, size: 1, files: [] };
  sd.status = async () => ({ ...usual, installed: false, runner: null, runners: ["cpu"], defaultRunner: "cpu", models: [model] });
  const setupEngine = vi.fn(async () => ({ success: false, runner: "cpu", kind: "needs-library", error: "x", params: { library: "libgomp.so.1" } }));
  sd.setupEngine = setupEngine;
  render(<App />);
  await vi.waitFor(() => expect(setupEngine).toHaveBeenCalledTimes(1));

  const manager = { installed: [], incomplete: [], loaded: [], pulls: [], error: "", vram: 0, ram: 16 } as unknown as ModelManager;
  render(<ModelsPage manager={manager} settings={defaultSettings} chatModel="" onUpdate={vi.fn()} t={t} />);
  expect(await screen.findByText(/needs the library libgomp\.so\.1, and this computer does not have it/)).toBeTruthy();
  expect(setupEngine).toHaveBeenCalledTimes(1);
});

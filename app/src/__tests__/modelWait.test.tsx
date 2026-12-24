// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";
import { WorkBlock } from "../chat/WorkBlock";
import { watchModelLoads, type ModelLoadEvent } from "../chat/modelLoad";
import { translations } from "../translations";
import type { SearchStep } from "../types";

// The row under a reply while a model loads and the engine reads the prompt.

let push: (event: ModelLoadEvent) => void;
let stop: () => void;

beforeEach(() => {
  vi.useFakeTimers({ now: 1_000_000 });
  vi.stubGlobal("draggy", {
    gguf: {
      onStage: (listener: typeof push) => {
        push = (event) => act(() => listener(event));
        return () => {};
      },
    },
  });
  stop = watchModelLoads();
});
afterEach(() => {
  cleanup();
  stop();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const MODEL = "Qwen3-8B-Q4_K_M.gguf";
const loading: SearchStep = { id: "l1", type: "loading", content: "Loading", isComplete: false, model: `gguf:${MODEL}` };
const element = (step: SearchStep, language = "en") => <WorkBlock step={step} t={(key) => translations[language][key]} />;
const show = (step: SearchStep, language?: string) => render(element(step, language));
const row = (container: HTMLElement) => ({
  phase: screen.getByRole("status").textContent,
  figures: container.querySelector("[role=status] + [aria-hidden]")?.textContent ?? null,
});
const wait = (ms: number) => act(() => vi.advanceTimersByTime(ms));

describe("the phase of a model load", () => {
  it("names each phase, with a percentage only where there is one", () => {
    const { container } = show(loading);
    expect(row(container)).toEqual({ phase: "Loading Qwen3-8B", figures: null });
    push({ model: MODEL, stage: "preparing" });
    expect(row(container)).toEqual({ phase: "Preparing the engine download", figures: null });
    push({ model: MODEL, stage: "downloading", percent: 12 });
    expect(row(container)).toEqual({ phase: "Downloading the engine", figures: "12%" });
    push({ model: MODEL, stage: "verifying" });
    expect(row(container)).toEqual({ phase: "Checking the engine download", figures: null });
    push({ model: MODEL, stage: "extracting" });
    expect(row(container)).toEqual({ phase: "Unpacking the engine", figures: null });
    push({ model: MODEL, stage: "starting" });
    expect(row(container)).toEqual({ phase: "Starting the engine", figures: null });
    push({ model: MODEL, stage: "loading", percent: 0 });
    expect(row(container)).toEqual({ phase: "Loading Qwen3-8B", figures: null });
    push({ model: MODEL, stage: "loading", percent: 30 });
    expect(row(container)).toEqual({ phase: "Loading Qwen3-8B", figures: "30%" });
    push({ model: MODEL, stage: "readying" });
    expect(row(container)).toEqual({ phase: "Getting Qwen3-8B ready", figures: null });
  });

  it("says why a model is loaded again", () => {
    show(loading);
    const phase = () => screen.getByRole("status").textContent;
    push({ model: MODEL, stage: "loading", cause: "replaces", previous: "Phi-5-mini-Q8_0.gguf" });
    expect(phase()).toBe("Loading Qwen3-8B in place of Phi-5-mini");
    push({ model: MODEL, stage: "loading", cause: "replaces", previous: "Qwen3-8B-Q8_0.gguf" });
    expect(phase()).toBe("Loading Qwen3-8B");
    push({ model: MODEL, stage: "loading", cause: "larger-context" });
    expect(phase()).toBe("Reloading Qwen3-8B for a larger context");
    push({ model: MODEL, stage: "loading", cause: "smaller-context" });
    expect(phase()).toBe("Reloading Qwen3-8B for a smaller context");
    push({ model: MODEL, stage: "loading", cause: "engine-stopped" });
    expect(phase()).toBe("Reloading Qwen3-8B because the engine stopped");
  });

  it("tells the time left from the measured pace, and counts it down", () => {
    const { container } = show(loading);
    push({ model: MODEL, stage: "loading", percent: 0 });
    for (const percent of [10, 20, 30, 40]) {
      wait(2_000);
      push({ model: MODEL, stage: "loading", percent });
    }
    expect(row(container).figures).toBe("40% · about 10 s left");
    wait(5_000);
    expect(row(container).figures).toBe("40% · about 7 s left");
    // Overdue: the time is not known any more, so none is told.
    wait(10_000);
    expect(row(container).figures).toBe("40%");
  });

  it("knows the phase in a chat opened in the middle of the load", () => {
    push({ model: MODEL, stage: "loading", percent: 55 });
    const { container } = show(loading);
    expect(row(container)).toEqual({ phase: "Loading Qwen3-8B", figures: "55%" });
  });

  it("shows two chats that wait for one model the same", () => {
    push({ model: MODEL, stage: "loading", percent: 55 });
    show(loading);
    show({ ...loading, id: "l2" });
    expect(screen.getAllByText("55%")).toHaveLength(2);
  });

  it("takes nothing from another model's load", () => {
    const { container } = show(loading);
    push({ model: "Phi-5-mini-Q8_0.gguf", stage: "loading", percent: 70, cause: "replaces", previous: MODEL });
    expect(row(container)).toEqual({ phase: "Loading Qwen3-8B", figures: null });
  });

  it("keeps the new model's phase when the replaced one ends late, and forgets a phase that ended", () => {
    const { container } = show(loading);
    push({ model: MODEL, stage: "loading", percent: 40 });
    push({ model: "Phi-5-mini-Q8_0.gguf", stage: "ended" });
    expect(row(container).figures).toBe("40%");
    push({ model: MODEL, stage: "ended" });
    expect(row(container).figures).toBeNull();
  });
});

describe("the prompt being read", () => {
  const prompt = (processed: number, time_ms: number) => ({ total: 5944, cache: 4440, processed, time_ms });

  it("counts only the tokens that were not cached", () => {
    const { container } = show({ ...loading, loaded: true, prompt: prompt(4952, 3735) });
    // 512 of 1,504 new tokens in 3.7 s: 137 a second. The cached ones would have made it 83% and 1,326 a second.
    expect(row(container)).toEqual({ phase: "Reading the prompt", figures: "34% · 137 tok/s · about 7 s left" });
  });

  it("shows no speed before it is measured", () => {
    const { container } = show({ ...loading, prompt: prompt(4952, 1_000) });
    // Only a second of reading so far: the percentage shows, the speed and time wait for two seconds.
    expect(row(container)).toEqual({ phase: "Reading the prompt", figures: "34%" });
  });

  it("shows no speed while nothing has been read", () => {
    const { container } = show({ ...loading, prompt: prompt(4440, 5_000) });
    expect(row(container)).toEqual({ phase: "Reading the prompt", figures: null });
  });

  it("shows no percentage for a prompt that was cached whole", () => {
    const { container } = show({ ...loading, prompt: { total: 100, cache: 100, processed: 100, time_ms: 0 } });
    expect(row(container)).toEqual({ phase: "Reading the prompt", figures: null });
  });

  it("follows the load once the model is up, whatever another start reports", () => {
    const { container, rerender } = show(loading);
    push({ model: MODEL, stage: "loading", percent: 90 });
    rerender(element({ ...loading, loaded: true }));
    expect(row(container)).toEqual({ phase: "Waiting for the engine", figures: null });
    rerender(element({ ...loading, loaded: true, prompt: prompt(4440, 0) }));
    expect(row(container)).toEqual({ phase: "Reading the prompt", figures: null });
  });

  it("announces the phase and never the figures", () => {
    const { container, rerender } = show({ ...loading, prompt: prompt(4440, 0) });
    const status = screen.getByRole("status");
    let announced = 0;
    const observer = new MutationObserver((records) => (announced += records.length));
    observer.observe(status, { childList: true, characterData: true, subtree: true });
    for (const [processed, ms] of [[4952, 3735], [5464, 7890], [5944, 12250]]) {
      rerender(element({ ...loading, prompt: prompt(processed, ms) }));
      wait(1_000);
    }
    announced += observer.takeRecords().length;
    expect(row(container).figures).toBe("100% · 123 tok/s");
    expect(announced).toBe(0);
  });

  it.each([
    ["fr", "Lecture de l'invite", "34 % · 137 jet/s · encore 7 s environ"],
    ["es", "Leyendo la petición", "34 % · 137 tok/s · aprox. 7 s restantes"],
    ["ru", "Читаем запрос", "34% · 137 ток/с · осталось около 7 с"],
  ])("says it in %s", (language, phase, figures) => {
    const { container } = show({ ...loading, prompt: prompt(4952, 3735) }, language);
    expect(row(container)).toEqual({ phase, figures });
  });
});

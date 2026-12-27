// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

const MODEL = "plain-7b.gguf";
const TOOLS_QUESTION = /can use tools.*Yes lets it try anyway/;
const THINKING_QUESTION = /can think before it answers.*Yes asks it to think anyway/;

let database: Record<string, string>;

/** A fresh module each time, as after a restart: what survives is what the database holds. */
async function startApp() {
  vi.resetModules();
  return import("../llama");
}

beforeEach(() => {
  database = {};
  Object.assign(window, {
    draggy: {
      db: {
        get: async (key: string) => (key in database ? { value: database[key] } : undefined),
        set: async (key: string, value: string) => void (database[key] = value),
      },
      gguf: { listModels: async () => [{ filename: MODEL, contextLength: 8192, capabilities: ["completion"] }] },
    },
  });
});

afterEach(() => {
  cleanup();
  Reflect.deleteProperty(window, "draggy");
});

describe("turning on what a model was detected without", () => {
  it("adds only the capability asked for, and tells open screens", async () => {
    const llama = await startApp();
    expect((await llama.getModelInfo(MODEL))?.capabilities).toEqual(["completion"]);

    const listener = vi.fn();
    const stop = llama.onModelInfoChange(listener);
    await llama.forceCapability(MODEL, "tools", true);
    stop();

    expect(listener).toHaveBeenCalledOnce();
    const info = await llama.getModelInfo(MODEL);
    expect(info?.forced).toEqual(["tools"]);
    expect(llama.needsTextModeTools(info)).toBe(false);
    expect(llama.hasCapability(info, "thinking")).toBe(false);
    expect(await llama.recalledCapabilities(MODEL)).toEqual(["completion", "tools"]);
  });

  it("outlives a restart, and leaves the detected record alone", async () => {
    const llama = await startApp();
    await llama.getModelInfo(MODEL);
    await llama.forceCapability(MODEL, "thinking", true);

    const restarted = await startApp();
    expect((await restarted.getModelInfo(MODEL))?.capabilities).toEqual(["completion", "thinking"]);
    expect(JSON.parse(database.modelCapabilities)).toEqual({ [MODEL]: ["completion"] });
  });

  it("goes back to what was detected when turned off", async () => {
    const llama = await startApp();
    await llama.forceCapability(MODEL, "tools", true);
    await llama.forceCapability(MODEL, "tools", false);

    const info = await llama.getModelInfo(MODEL);
    expect(info?.capabilities).toEqual(["completion"]);
    expect(info?.forced).toBeUndefined();
    expect(JSON.parse(database.forcedCapabilities)).toEqual({});
  });
});

describe("the composer's question", () => {
  async function renderComposer(props: Record<string, unknown>) {
    const llama = await startApp();
    const { ComposerPreview } = await import("../ui/gallery/ComposerPreview");
    render(<ComposerPreview model={MODEL} {...props} />);
    return llama;
  }
  const answer = async (name: "Yes" | "No") =>
    act(async () => {
      fireEvent.click(screen.getByText(name, { selector: "button, button *" }));
    });
  const gauge = () => screen.getByTestId("effort-gauge");

  it("asks before turning tools on, and does it on Yes", async () => {
    const llama = await renderComposer({ toolsUnavailable: true });
    fireEvent.click(screen.getByTestId("web-switch"));
    expect(screen.getByText(TOOLS_QUESTION)).toBeTruthy();
    expect((await llama.getModelInfo(MODEL))?.forced).toBeUndefined();

    await answer("Yes");
    expect(screen.queryByText(TOOLS_QUESTION)).toBeNull();
    expect((await llama.getModelInfo(MODEL))?.forced).toEqual(["tools"]);
  });

  it("changes nothing on No", async () => {
    const llama = await renderComposer({ toolsUnavailable: true });
    fireEvent.click(screen.getByTestId("web-switch"));
    await answer("No");
    expect(screen.queryByText(TOOLS_QUESTION)).toBeNull();
    expect((await llama.getModelInfo(MODEL))?.forced).toBeUndefined();
  });

  it("asks before turning thinking on from the gauge, at the level clicked", async () => {
    const llama = await renderComposer({ thinkingUnavailable: true, effort: "low" });
    fireEvent.click(gauge().querySelector('span[data-level="high"]')!);
    expect(screen.getByText(THINKING_QUESTION)).toBeTruthy();
    expect(screen.queryByText(TOOLS_QUESTION)).toBeNull();
    await answer("Yes");
    expect((await llama.getModelInfo(MODEL))?.forced).toEqual(["thinking"]);
    expect(gauge().getAttribute("aria-valuetext")).toContain("High");
  });

  it("says on the gauge that tools stop this model's thinking, and only while it has tools", async () => {
    const modelInfo = { contextLength: 8192, capabilities: ["completion", "tools", "thinking"], parameterCount: null, quantization: null, toolsStopThinking: true };
    await renderComposer({ modelInfo, effort: "high" });
    expect(gauge().getAttribute("aria-valuetext")).toContain("answers without thinking when it has tools");
    cleanup();
    await renderComposer({ modelInfo, effort: "high", toolsUnavailable: true });
    expect(gauge().getAttribute("aria-valuetext")).not.toContain("answers without thinking when it has tools");
  });

  it("asks from the gauge's keys and from the shortcut", async () => {
    await renderComposer({ thinkingUnavailable: true });
    fireEvent.keyDown(gauge(), { key: "Enter" });
    expect(screen.getByText(THINKING_QUESTION)).toBeTruthy();
    await answer("No");
    fireEvent.keyDown(window, { key: "E", ctrlKey: true, shiftKey: true });
    expect(screen.getByText(THINKING_QUESTION)).toBeTruthy();
  });

  it("offers the way back in the add menu", async () => {
    const llama = await renderComposer({
      modelInfo: { contextLength: 8192, capabilities: ["completion", "tools"], parameterCount: null, quantization: null, forced: ["tools"] },
    });
    await llama.forceCapability(MODEL, "tools", true);
    fireEvent.click(screen.getByRole("button", { name: "Add context" }));
    await act(async () => {
      fireEvent.click(screen.getByText("Tools turned on anyway"));
    });
    expect((await llama.getModelInfo(MODEL))?.forced).toBeUndefined();
  });
});

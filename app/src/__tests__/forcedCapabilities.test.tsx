// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";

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

describe("what the composer asks about", () => {
  /** What a chat with a provider's model holds the model to be without. */
  async function unavailable(listed: { capabilities: string[]; unknown: string[] }) {
    const models = vi.fn(async () => ({ success: true, models: [{ id: "m", contextLength: 8192, ...listed }] }));
    Object.assign(window.draggy!, { providers: { list: async () => [], models } });
    await startApp();
    const { useChatSession } = await import("../chat/useChatSession");
    const nothing = () => {};
    const chat = { id: "c", title: "", messages: [], updatedAt: 0 } as never;
    const { result } = renderHook(() =>
      useChatSession({ model: "@c1/m", chat, surface: "chat", settings: {} as never, skills: [], onNewChat: nothing, onOpenSettings: nothing, onPatchSettings: nothing, t: (key) => key }),
    );
    await waitFor(() => expect(result.current.modelInfo).not.toBeNull());
    return { thinking: result.current.thinkingUnavailable, tools: result.current.toolsUnavailable };
  }

  it("is only what a model is known to lack, never what nobody knows", async () => {
    expect(await unavailable({ capabilities: ["completion"], unknown: ["tools", "thinking"] })).toEqual({ thinking: false, tools: false });
    expect(await unavailable({ capabilities: ["completion"], unknown: [] })).toEqual({ thinking: true, tools: true });
  });
});

describe("a server that refuses tools", () => {
  it("is told of once an answer came without them, and not when it was known before", async () => {
    let refusedAt: number | undefined = 1;
    const models = vi.fn(async () => ({ success: true, models: [{ id: "m", contextLength: 8192, capabilities: ["completion"], toolsRefusedAt: refusedAt }] }));
    Object.assign(window.draggy!, { providers: { list: async () => [], models } });
    const llama = await startApp();
    const { useChatSession } = await import("../chat/useChatSession");
    const { translations } = await import("../translations");
    const nothing = () => {};
    const chat = { id: "c", title: "", messages: [], updatedAt: 0 } as never;
    const { result } = renderHook(() =>
      useChatSession({ model: "@c1/m", chat, surface: "chat", settings: {} as never, skills: [], onNewChat: nothing, onOpenSettings: nothing, onPatchSettings: nothing, t: (key) => translations.en[key] }),
    );
    await waitFor(() => expect(result.current.modelInfo?.toolsRefusedAt).toBe(1));
    expect(result.current.fileErrors).toEqual([]);

    refusedAt = 2;
    act(() => llama.forgetRemoteModelInfo());
    await waitFor(() => expect(result.current.fileErrors).toEqual([translations.en.toolsRefused.replace("{model}", "m")]));
  });
});

describe("the note that a model does not think with tools", () => {
  const NOTE = "effortAutoStopsWithTools";

  /** A composer on the real chat session, over a provider whose listing the test decides. */
  async function openChat(model: string, stopped: string[]) {
    const listing = async () => ({
      success: true,
      models: ["plain", "strict"].map((id) => ({ id, contextLength: 8192, capabilities: ["completion", "tools", "thinking"], ...(stopped.includes(id) && { toolsStopAuto: true }) })),
    });
    Object.assign(window.draggy!, { providers: { list: async () => [], models: vi.fn(listing) } });
    const llama = await startApp();
    const { useChatSession } = await import("../chat/useChatSession");
    const { ComposerPreview } = await import("../ui/gallery/ComposerPreview");
    const { translations } = await import("../translations");
    const nothing = () => {};
    const chat = { id: "c", title: "", messages: [], updatedAt: 0 } as never;
    const settings = { effort: "auto" } as never;
    function Chat({ model }: { model: string }) {
      const { modelInfo } = useChatSession({ model, chat, surface: "chat", settings, skills: [], onNewChat: nothing, onOpenSettings: nothing, onPatchSettings: nothing, t: (key) => key });
      return <ComposerPreview model={model} modelInfo={modelInfo} effort="auto" />;
    }
    const words = translations.en[NOTE];
    const { rerender } = render(<Chat model={model} />);
    return {
      llama,
      infoButton: () => screen.findByRole("button", { name: words }),
      noInfoButton: () => waitFor(() => expect(screen.queryByRole("button", { name: words })).toBeNull()),
      openNote: () => screen.queryAllByRole("status").some((status) => status.textContent === words),
      switchTo: (next: string) => rerender(<Chat model={next} />),
    };
  }

  it("stays closed when the app starts on such a model, and when one is switched to", async () => {
    const chat = await openChat("@c1/strict", ["strict"]);
    await chat.infoButton();
    expect(chat.openNote()).toBe(false);

    chat.switchTo("@c1/plain");
    await chat.noInfoButton();
    chat.switchTo("@c1/strict");
    await chat.infoButton();
    expect(chat.openNote()).toBe(false);
  });

  it("opens by itself when an answer teaches it about the model in use", async () => {
    const stopped: string[] = [];
    const chat = await openChat("@c1/strict", stopped);
    await waitFor(() => expect(window.draggy!.providers!.models).toHaveBeenCalled());
    await act(async () => {});
    stopped.push("strict");
    act(() => chat.llama.forgetRemoteModelInfo());
    await chat.infoButton();
    expect(chat.openNote()).toBe(true);
  });
});

describe("choices that can't be read", () => {
  /** The database refuses that many reads of the choices: the first with an answer that says so, the others by failing. */
  function refuseReads(count: number) {
    let refused = 0;
    const db = window.draggy!.db!;
    const get = db.get;
    db.get = async (key: string) => {
      if (key !== "forcedCapabilities" || refused >= count) return get(key);
      if (refused++ === 0) return { success: false, error: "database is locked" };
      throw new Error("database is locked");
    };
  }

  it("are read again, and a choice made until then joins them", async () => {
    database.forcedCapabilities = JSON.stringify({ "other.gguf": ["thinking"] });
    refuseReads(2);
    const llama = await startApp();
    await llama.forceCapability(MODEL, "tools", true);
    expect(JSON.parse(database.forcedCapabilities)).toEqual({ "other.gguf": ["thinking"] });
    expect((await llama.getModelInfo(MODEL))?.forced).toEqual(["tools"]);

    expect((await llama.getModelInfo(MODEL))?.forced).toEqual(["tools"]);
    expect(JSON.parse(database.forcedCapabilities)).toEqual({ "other.gguf": ["thinking"], [MODEL]: ["tools"] });
  });

  it("are never saved over when no read works", async () => {
    const saved = JSON.stringify({ [MODEL]: ["tools"] });
    database.forcedCapabilities = saved;
    refuseReads(Infinity);
    const llama = await startApp();
    await llama.forceCapability(MODEL, "thinking", true);
    await llama.forceCapability(MODEL, "tools", false);

    expect((await llama.getModelInfo(MODEL))?.forced).toEqual(["thinking"]);
    expect(database.forcedCapabilities).toBe(saved);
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

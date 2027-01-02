// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import { renderHook, waitFor } from "@testing-library/react";
import { pickedEffort, sameGeneration, useChatGeneration } from "../app/useChatGeneration";
import type { ChatSession, EffortLevel } from "../types";

// Each chat keeps the model and thinking level it was left on, and gets them back when reopened.

const chat = (id: string, generation?: ChatSession["generation"]): ChatSession => ({
  id,
  title: id,
  messages: [],
  updatedAt: 1,
  isGenerating: false,
  generation,
});

function open(session: ChatSession | undefined, over: Partial<Parameters<typeof useChatGeneration>[0]> = {}) {
  const calls = { applyEffort: vi.fn(), applyModel: vi.fn(), save: vi.fn() };
  const props = {
    ready: true,
    chatId: session?.id ?? "new",
    session,
    mode: "chat" as const,
    allowMaxInChat: true,
    effort: "medium" as EffortLevel,
    startEffort: "medium" as EffortLevel,
    model: "current:8b" as string | null,
    canUseModel: async () => true,
    ...calls,
    ...over,
  };
  const view = renderHook((p: typeof props) => useChatGeneration(p), { initialProps: props });
  return { ...calls, view, props };
}

describe("reopening a chat", () => {
  it("puts back the thinking level and the model it was left on", async () => {
    const { applyEffort, applyModel, save } = open(chat("a", { model: "old:70b", effort: "high" }));

    expect(applyEffort).toHaveBeenCalledWith("high");
    await waitFor(() => expect(applyModel).toHaveBeenCalledWith("old:70b"));
    expect(save).not.toHaveBeenCalled();
  });

  it("restores once per chat, so a later change in the composer is not undone", () => {
    const { applyEffort, view, props } = open(chat("a", { effort: "high" }));
    expect(applyEffort).toHaveBeenCalledTimes(1);

    view.rerender({ ...props, effort: "low" });
    expect(applyEffort).toHaveBeenCalledTimes(1);
  });

  it("restores again when another chat is opened", () => {
    const { applyEffort, view, props } = open(chat("a", { effort: "high" }));
    view.rerender({ ...props, chatId: "b", session: chat("b", { effort: "low" }) });

    expect(applyEffort).toHaveBeenLastCalledWith("low");
  });

  it("skips a model that is gone, and a level the mode does not allow", async () => {
    const { applyEffort, applyModel } = open(chat("a", { model: "gone:1b", effort: "max", knowsAuto: true }), {
      canUseModel: async () => false,
      allowMaxInChat: false,
    });

    await Promise.resolve();
    expect(applyEffort).not.toHaveBeenCalled();
    expect(applyModel).not.toHaveBeenCalled();
  });

  it("gives a chat that never had settings the ones in use", () => {
    const { save, applyEffort } = open(chat("old"));

    expect(save).toHaveBeenCalledWith("old", { model: "current:8b", effort: "medium", knowsAuto: true });
    expect(applyEffort).not.toHaveBeenCalled();
  });

  it("reads a Max saved before Auto existed as Auto, and one saved since as Max", () => {
    expect(open(chat("old", { effort: "max" })).applyEffort).toHaveBeenCalledWith("auto");
    expect(open(chat("new", { effort: "max", knowsAuto: true })).applyEffort).toHaveBeenCalledWith("max");
  });

  it("waits for a chat to exist before saving anything", () => {
    const { save } = open(undefined);
    expect(save).not.toHaveBeenCalled();
  });
});

describe("where a new chat starts", () => {
  it("is the last level picked, unless the user keeps a fixed one", () => {
    expect(pickedEffort("last", "auto")).toEqual({ effort: "auto", defaultEffort: "auto" });
    expect(pickedEffort("defaults", "max")).toEqual({ effort: "max" });
  });

  it("starts a blank chat there once, and leaves a level picked in it alone", () => {
    const { applyEffort, view, props } = open(undefined, { effort: "max", startEffort: "low" });
    expect(applyEffort).toHaveBeenCalledExactlyOnceWith("low");

    view.rerender({ ...props, effort: "high" });
    expect(applyEffort).toHaveBeenCalledTimes(1);
  });

  it("is not moved by the level of an old chat that was opened in between", () => {
    const { applyEffort, view, props } = open(undefined, { effort: "low", startEffort: "low" });
    view.rerender({ ...props, effort: "low", chatId: "a", session: chat("a", { effort: "high" }) });
    expect(applyEffort).toHaveBeenLastCalledWith("high");

    view.rerender({ ...props, effort: "high" });
    expect(applyEffort).toHaveBeenLastCalledWith("low");
  });

  it("puts an old chat back on its level after a look at a new one", () => {
    const old = chat("a", { effort: "high", knowsAuto: true });
    const { applyEffort, view, props } = open(old, { effort: "auto", startEffort: "auto" });
    expect(applyEffort).toHaveBeenLastCalledWith("high");

    view.rerender({ ...props, effort: "high", chatId: "new", session: undefined });
    expect(applyEffort).toHaveBeenLastCalledWith("auto");
    view.rerender({ ...props, effort: "auto" });
    expect(applyEffort.mock.calls).toEqual([["high"], ["auto"], ["high"]]);
  });

  it("compares the model, the level and No limits", () => {
    expect(sameGeneration({ model: "a", effort: "low" }, { model: "a", effort: "low" })).toBe(true);
    expect(sameGeneration({ model: "a" }, { model: "b" })).toBe(false);
    expect(sameGeneration(null, undefined)).toBe(true);
  });
});

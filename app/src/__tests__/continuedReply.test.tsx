// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render } from "@testing-library/react";
import { defaultSettings } from "../app/settings";
import AssistantTurn from "../chat/AssistantTurn";
import type { Message, SearchStep } from "../types";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const ignore = () => undefined;
const turn = (steps: SearchStep[], text: string, isGenerating: boolean) => {
  const message: Message = { id: "a1", role: "assistant", content: text };
  return (
    <AssistantTurn msg={message} displayMsg={message} idx={1} text={text} steps={steps} live isGenerating={isGenerating}
      isLast onRegenerate={ignore} onSwitchVersion={ignore} copiedIndex={null} copyToClipboard={ignore}
      settings={defaultSettings} totalVersions={1} currentVersionIndex={0} t={(key) => key} />
  );
};
const written = (id: string, content: string, isComplete = false): SearchStep => ({ id, type: "text", content, isComplete });

/** A stopped reply that is continued goes on where it ended: what is there already is neither taken away nor written again. */
describe("a continued reply", () => {
  const FIRST = "The first part is about boats.\n\nThe second part is about the water and";

  it.each([
    ["one that was there when the chat opened", [turn([], FIRST, false)]],
    ["one that was written just now", [turn([written("s1", FIRST)], "", true), turn([], FIRST, false)]],
  ])("keeps its text: %s", (_, before) => {
    // Without motion the text is there at once, so the test needs no clock.
    vi.stubGlobal("matchMedia", () => ({ matches: true, addEventListener: ignore, removeEventListener: ignore }));
    const { container, rerender } = render(before[0]);
    for (const state of before.slice(1)) rerender(state);
    const first = [...container.querySelectorAll("p")].find((p) => p.textContent?.includes("boats"));
    expect(first).toBeTruthy();
    for (const state of [
      turn([written("s2", "")], FIRST, true),
      turn([written("s2", `${FIRST} the`)], FIRST, true),
      turn([written("s2", `${FIRST} the wind.`)], FIRST, true),
      turn([], `${FIRST} the wind.`, true),
      turn([], `${FIRST} the wind.`, false),
    ]) {
      rerender(state);
      expect(container.contains(first!)).toBe(true);
      expect(container.textContent).toContain("about the water and");
      expect(container.textContent?.split("about boats")).toHaveLength(2);
    }
  });

  it("reveals only the new text", () => {
    const { container, rerender } = render(turn([], FIRST, false));
    rerender(turn([written("s2", `${FIRST} the wind. ${"More of it. ".repeat(40)}`)], FIRST, true));
    expect(container.textContent).toContain("about the water and");
    expect(container.textContent).not.toContain("More of it.");
  });

  it("keeps its text when a tool is called after it", () => {
    const { container, rerender } = render(turn([], FIRST, false));
    const first = container.querySelector("p");
    rerender(turn([written("s2", `${FIRST} the wind.`)], FIRST, true));
    rerender(turn([written("s2", `${FIRST} the wind.`, true), written("s3", "Next.")], "", true));
    expect(container.contains(first)).toBe(true);
    rerender(turn([written("s2", `${FIRST} the wind.`, true)], "Next.", true));
    expect(container.contains(first)).toBe(true);
    expect(container.textContent?.split("about boats")).toHaveLength(2);
  });
});

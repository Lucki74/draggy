// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AssistantTurn } from "../chat/AssistantTurn";
import { defaultSettings } from "../app/settings";
import type { SearchStep } from "../types";

/** The spark and its word under a busy reply. Between the last word and the end of the turn there is a moment, and
 * the mark must not flash in it. */

const noop = () => {};
const text = (content: string, isComplete: boolean) => ({ id: "t1", type: "text", content, isComplete }) as SearchStep;
const command = { id: "c1", type: "command", content: "ls", isComplete: true } as SearchStep;
const thinking = { id: "th1", type: "thinking", content: "", isComplete: false } as SearchStep;

const turn = (steps: SearchStep[], reply = "", isGenerating = true) => {
  const msg = { id: "a1", role: "assistant" as const, content: reply };
  return (
    <AssistantTurn
      msg={msg}
      displayMsg={msg}
      idx={1}
      text={reply}
      steps={steps}
      live
      isGenerating={isGenerating}
      isLast
      onRegenerate={noop}
      onSwitchVersion={noop}
      copiedIndex={null}
      copyToClipboard={noop}
      settings={defaultSettings}
      totalVersions={1}
      currentVersionIndex={0}
      t={(key) => key}
    />
  );
};
const mark = () => screen.queryByRole("status");
const pass = (ms: number) => act(() => vi.advanceTimersByTime(ms));

beforeEach(() => void vi.useFakeTimers());
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

it("stays away when the reply is written and its turn ends right after", () => {
  const { rerender } = render(turn([]));
  rerender(turn([text("All done.", false)]));
  rerender(turn([text("All done.", true)]));
  expect(mark()).toBeNull();
  rerender(turn([], "All done."));
  expect(mark()).toBeNull();
  pass(100);
  rerender(turn([], "All done.", false));
  pass(1000);
  expect(mark()).toBeNull();
});

it.each([
  ["a step", [text("Let me look.", true), thinking], ""],
  ["the reply", [thinking], "Let me look."],
])("comes once the text in %s has stood still for half a second", (_, steps, reply) => {
  const { rerender } = render(turn([]));
  rerender(turn([text("Let me look.", false)]));
  rerender(turn(steps, reply));
  pass(450);
  expect(mark()).toBeNull();
  pass(100);
  expect(mark()).toBeTruthy();
});

it("shows at once before the first word, after a tool, and in a busy chat that is opened", () => {
  const { rerender } = render(turn([]));
  expect(mark()).toBeTruthy();
  rerender(turn([text("Let me look.", false)]));
  expect(mark()).toBeNull();
  rerender(turn([text("Let me look.", true), command, thinking]));
  expect(mark()).toBeTruthy();
  cleanup();
  render(turn([text("Let me look.", true), thinking]));
  expect(mark()).toBeTruthy();
});

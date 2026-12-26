// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { useLiveMessage } from "../app/liveSessions";
import { useSessions } from "../app/useSessions";
import type { ChatSession, Message, SearchStep } from "../types";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

const CHUNK_MS = 150;
const CHUNKS = 27;

const command: SearchStep = { id: "command", type: "command", content: "Running `npm test`", isComplete: false };
const answer: Message = { id: "answer", role: "assistant", content: "", steps: [command] };
const running: ChatSession = {
  id: "chat",
  title: "Chat",
  updatedAt: 1,
  isGenerating: true,
  messages: [{ id: "ask", role: "user", content: "Run the tests" }, answer],
};

const outputOf = (message: Message | undefined) => message?.steps?.[0].stdout;

beforeEach(() => {
  vi.useFakeTimers();
  installFakeDraggyApi();
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  clearFakeDraggyApi();
});

/** The window with one command running, and the row that shows it. */
async function openRunningCommand() {
  const published: ChatSession[][] = [];
  const store = renderHook(() => {
    const held = useSessions();
    if (published.at(-1) !== held.sessions) published.push(held.sessions);
    return held;
  });
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(store.result.current.hydrated).toBe(true);
  act(() => store.result.current.addSession(running));
  const row = renderHook(() => useLiveMessage("chat", answer, 1));

  const patch = (fields: Partial<SearchStep>) =>
    act(() => {
      const steps = store.result.current.getSession("chat")!.messages[1].steps!;
      store.result.current.patchActiveMessage("chat", { steps: [{ ...steps[0], ...fields }] }, undefined, "answer");
    });
  const windowMessage = () => store.result.current.sessions[0].messages[1];
  // The first output opens the pane, which the whole window shows.
  patch({ stdout: "start" });
  published.length = 0;
  return { published, row, patch, windowMessage };
}

describe("a command printing while it runs", () => {
  it("reaches its row on every chunk and the whole window once a second", async () => {
    const { published, row, patch, windowMessage } = await openRunningCommand();
    for (let chunk = 1; chunk <= CHUNKS; chunk++) {
      await act(() => vi.advanceTimersByTimeAsync(CHUNK_MS));
      patch({ stdout: `line ${chunk}` });
      expect(outputOf(row.result.current)).toBe(`line ${chunk}`);
    }

    expect(published).toHaveLength(3);
    expect(outputOf(windowMessage())).toBe("line 21");
  });

  it.each<[string, Partial<SearchStep>]>([
    ["finishes", { isComplete: true }],
    ["fails", { isComplete: true, failed: true }],
    ["could not run", { isComplete: true, type: "error" }],
  ])("reaches the whole window at once when it %s", async (_name, end) => {
    const { published, row, patch, windowMessage } = await openRunningCommand();
    patch({ stdout: "start, more" });
    expect(published).toHaveLength(0);

    patch({ stdout: "start, more, end", ...end });

    expect(published).toHaveLength(1);
    expect(windowMessage().steps?.[0]).toMatchObject({ stdout: "start, more, end", ...end });
    expect(outputOf(row.result.current)).toBe("start, more, end");
  });
});

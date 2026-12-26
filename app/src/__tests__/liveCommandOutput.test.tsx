// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { useLiveMessage } from "../app/liveSessions";
import { useSessions } from "../app/useSessions";
import type { ChatSession, Message, SearchStep } from "../types";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

const CHUNK_MS = 150;
const CHUNKS = 27;
/** How long the whole window may lag behind the command. */
const PUBLISH_MS = 1000;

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
  return { store, published, row, patch, windowMessage };
}

describe("a command printing while it runs", () => {
  it("reaches its row on every chunk and the whole window once a second", async () => {
    const { published, row, patch, windowMessage } = await openRunningCommand();
    for (let chunk = 1; chunk <= CHUNKS; chunk++) {
      await act(() => vi.advanceTimersByTimeAsync(CHUNK_MS));
      patch({ stdout: `line ${chunk}` });
      expect(outputOf(row.result.current)).toBe(`line ${chunk}`);
    }

    expect(published).toHaveLength(4);
    expect(outputOf(windowMessage())).toBe("line 26");
  });

  it("reaches the whole window when the command goes quiet after its last line", async () => {
    const { published, patch, windowMessage } = await openRunningCommand();
    await act(() => vi.advanceTimersByTimeAsync(CHUNK_MS));
    patch({ stdout: "start, ready" });

    await act(() => vi.advanceTimersByTimeAsync(PUBLISH_MS - CHUNK_MS - 1));
    expect(published).toHaveLength(0);
    await act(() => vi.advanceTimersByTimeAsync(1));
    expect(published).toHaveLength(1);
    expect(outputOf(windowMessage())).toBe("start, ready");

    await act(() => vi.advanceTimersByTimeAsync(10 * PUBLISH_MS));
    expect(published).toHaveLength(1);
  });

  it("does not reach the whole window a second time when a change took the last line along", async () => {
    const { published, patch } = await openRunningCommand();
    await act(() => vi.advanceTimersByTimeAsync(CHUNK_MS));
    patch({ stdout: "start, more" });
    await act(() => vi.advanceTimersByTimeAsync(CHUNK_MS));
    patch({ stdout: "start, more, end", isComplete: true });
    expect(published).toHaveLength(1);

    // Output after that change waits a full second again, not the rest of the first one.
    patch({ stdout: "start, more, end, late" });
    await act(() => vi.advanceTimersByTimeAsync(PUBLISH_MS - 1));
    expect(published).toHaveLength(1);
    await act(() => vi.advanceTimersByTimeAsync(1));
    expect(published).toHaveLength(2);
  });

  it("does not bring back a chat deleted before its last line was shown", async () => {
    const { store, published, patch } = await openRunningCommand();
    Object.assign(window.draggy!.db, { deleteChat: async () => ({ success: true }) });
    patch({ stdout: "start, more" });
    act(() => store.result.current.deleteSession("chat"));
    expect(published).toEqual([[]]);

    await act(() => vi.advanceTimersByTimeAsync(2 * PUBLISH_MS));
    expect(published).toEqual([[]]);
  });

  it("leaves no timer behind when the window goes away", async () => {
    const { store, row, patch } = await openRunningCommand();
    const before = vi.getTimerCount();
    patch({ stdout: "start, more" });
    expect(vi.getTimerCount()).toBe(before + 1);
    row.unmount();
    store.unmount();
    expect(vi.getTimerCount()).toBe(before);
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

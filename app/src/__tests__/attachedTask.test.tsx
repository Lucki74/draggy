// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import TasksView from "../terminal/TasksView";
import { applyTaskEvent, resetTaskStore } from "../tasks/taskStore";
import type { BackgroundTask, TaskEvent } from "../types";

/** Attaching to a task that goes on printing: every piece shows once, whether it came before, during or after the reading. */

const shown = vi.hoisted(() => ({ text: "", disposed: false }));
vi.mock("../terminal/xtermView", () => ({
  createTerminalView: async () => ({
    write: (text: string) => void (shown.text += text),
    focus() {},
    fit: () => null,
    dispose: () => void (shown.disposed = true),
  }),
}));

const task = { uid: "chat/t1", id: "t1", chatId: "chat", command: "npm run dev", status: "running", startedAt: 1, endedAt: null, canInput: true, lastLine: "" } as BackgroundTask;
const listeners = new Set<(event: TaskEvent) => void>();
const print = (chunk: string, total: number, uid = task.uid) => listeners.forEach((listen) => listen({ type: "output", chatId: "chat", uid, chunk, total }));
let answer: (value: unknown) => void;
let snapshot: ReturnType<typeof vi.fn>;

beforeEach(() => {
  shown.text = "";
  shown.disposed = false;
  snapshot = vi.fn(() => new Promise((resolve) => (answer = resolve)));
  const onEvent = (listen: (event: TaskEvent) => void) => {
    listeners.add(listen);
    return () => void listeners.delete(listen);
  };
  vi.stubGlobal("draggy", { tasks: { onEvent, snapshot, input: vi.fn(), resize: vi.fn(async () => ({ success: true })) } });
  applyTaskEvent({ type: "started", chatId: "chat", task });
});

afterEach(() => {
  cleanup();
  resetTaskStore();
  vi.unstubAllGlobals();
});

async function attach() {
  render(<TasksView t={(key) => key} />);
  fireEvent.click(screen.getByText("attachTask"));
  await waitFor(() => expect(snapshot).toHaveBeenCalledWith("chat/t1"));
}

it("shows what a task prints while its output is read, and nothing twice", async () => {
  await attach();
  // The reading holds "one" and "two"; the event for "two" arrives before its answer and the one for "one" after it.
  act(() => {
    print("two\n", 8);
    print("three\n", 14);
    print("elsewhere\n", 99, "chat/t2");
  });
  await act(async () => answer({ success: true, data: "one\ntwo\n", total: 8 }));
  act(() => {
    print("one\n", 4);
    print("four\n", 19);
  });
  expect(shown.text).toBe("one\ntwo\nthree\nfour\n");
});

it("goes on with new output when the earlier output cannot be read", async () => {
  await attach();
  act(() => print("three\n", 14));
  await act(async () => answer({ success: false, error: "That task is gone." }));
  expect(shown.text).toBe("three\n");
});

it("stops listening when it is left while the output is read", async () => {
  await attach();
  expect(listeners.size).toBe(1);
  fireEvent.click(screen.getByText("detachTask"));
  expect(listeners.size).toBe(0);
  await act(async () => answer({ success: true, data: "late", total: 4 }));
  expect(shown).toEqual({ text: "", disposed: true });
  expect(listeners.size).toBe(0);
});

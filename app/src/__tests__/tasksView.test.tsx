// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { applyTaskEvent, resetTaskStore } from "../tasks/taskStore";
import TasksView from "../terminal/TasksView";
import type { BackgroundTask } from "../types";

vi.mock("../terminal/xtermView", () => ({
  createTerminalView: async () => ({ write: () => {}, focus: () => {}, fit: () => null, dispose: () => {} }),
}));

const task: BackgroundTask = {
  uid: "chat/t1", id: "t1", chatId: "chat", command: "npm run dev", shell: "bash", mode: "pty", status: "running",
  exitCode: null, signal: null, startedAt: 1_000, endedAt: null, canInput: true, lastLine: "", error: null,
};

it("gives a task's buttons the height of the smallest button", () => {
  expect(readFileSync("src/index.css", "utf8").match(/^\.terminal-tasks-action \{[^}]*\}/m)?.[0]).toContain("min-height: 24px");
});

let listening = 0;
let answer: (snapshot: { data: string }) => void = () => {};

beforeEach(() => {
  resetTaskStore();
  listening = 0;
  const onEvent = () => {
    listening += 1;
    return () => void (listening -= 1);
  };
  (window as unknown as { draggy: unknown }).draggy = {
    tasks: { onEvent, input: vi.fn(), resize: vi.fn(), snapshot: () => new Promise((resolve) => (answer = resolve)) },
  };
  applyTaskEvent({ type: "started", chatId: "chat", task });
});

afterEach(() => {
  cleanup();
  resetTaskStore();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

it("listens to an attached task, and no longer once it was closed before its output came", async () => {
  render(<TasksView t={(key) => key} />);
  await act(async () => fireEvent.click(screen.getByRole("button", { name: "attachTask" })));
  await act(async () => answer({ data: "ready" }));
  expect(listening).toBe(1);
  await act(async () => fireEvent.click(screen.getByRole("button", { name: "detachTask" })));
  expect(listening).toBe(0);

  await act(async () => fireEvent.click(screen.getByRole("button", { name: "attachTask" })));
  await act(async () => fireEvent.click(screen.getByRole("button", { name: "detachTask" })));
  await act(async () => answer({ data: "ready" }));
  expect(listening).toBe(0);
});

it("says over an attached task how it ended", async () => {
  render(<TasksView t={(key) => key} />);
  await act(async () => fireEvent.click(screen.getByRole("button", { name: "attachTask" })));
  expect(screen.getByText(/^taskStatusRunning · /)).toBeTruthy();
  act(() => applyTaskEvent({ type: "ended", chatId: "chat", wake: false, task: { ...task, status: "failed", exitCode: 3, endedAt: 23_000 } }));
  expect(screen.getByText("taskStatusFailed · 22s")).toBeTruthy();
});

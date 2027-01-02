// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import App from "../App";
import type { AgentRequest, AgentResult } from "../agent/agentLoop";
import { SETTINGS_KEY } from "../storage";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";

const turns = vi.hoisted(() => [] as { request: AgentRequest; resolve: (result: AgentResult) => void }[]);

vi.mock("../agent/agentLoop", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../agent/agentLoop")>()),
  runAgentTurn: (request: AgentRequest) => new Promise<AgentResult>((resolve) => turns.push({ request, resolve })),
}));

const field = () => document.querySelector("form textarea") as HTMLTextAreaElement;
const settle = () => act(async () => new Promise((resolve) => setTimeout(resolve, 20)));
const rows = () => [...document.querySelectorAll("form li")].map((row) => row.getAttribute("aria-label"));
const undo = () => screen.queryByRole("button", { name: "Undo" });

async function queue(...lines: string[]) {
  for (const line of lines) {
    fireEvent.change(field(), { target: { value: line } });
    await act(async () => fireEvent.keyDown(field(), { key: "Enter", ctrlKey: true }));
    await settle();
  }
}

const clear = () => act(async () => fireEvent.click(screen.getByRole("button", { name: "Clear" })));

describe("undo after Clear", () => {
  beforeEach(async () => {
    turns.length = 0;
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    installFakeDraggyApi();
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" }, FIRST_LOAD);
    await settle();
    await queue("Hello", "first", "second");
    expect(rows()).toEqual(["1. first", "2. second"]);
  });

  afterEach(() => {
    vi.useRealTimers();
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  it("puts the messages back in order, ahead of what was queued since, and only once", async () => {
    await clear();
    expect(rows()).toEqual([]);
    expect(screen.getByText("2 queued messages cleared")).toBeTruthy();

    await queue("third");
    const button = undo()!;
    await act(async () => {
      fireEvent.click(button);
      fireEvent.click(button);
    });
    expect(rows()).toEqual(["1. first", "2. second", "3. third"]);
    expect(undo()).toBeNull();
  });

  it("names a single message as one", async () => {
    fireEvent.click(screen.getAllByRole("button", { name: "Remove from queue" })[0]);
    await clear();
    expect(screen.getByText("1 queued message cleared")).toBeTruthy();
  });

  it("restores into the chat the messages came from, whichever is open", async () => {
    await clear();
    await act(async () => fireEvent.click(screen.getAllByRole("button", { name: /^New chat/ })[0]));
    await settle();
    await act(async () => fireEvent.click(undo()!));
    expect(rows()).toEqual([]);
    await act(async () => fireEvent.click(screen.getAllByText("Hello")[0]));
    await settle();
    expect(rows()).toEqual(["1. first", "2. second"]);
  });

  it("sends nothing by itself when the reply has ended", async () => {
    await clear();
    await act(async () => turns[0].resolve({ content: "Done.", steps: [], stopped: false } as unknown as AgentResult));
    await settle();
    await act(async () => fireEvent.click(undo()!));
    await settle();
    expect(rows()).toEqual(["1. first", "2. second"]);
    expect(turns).toHaveLength(1);
  });

  it("brings back the notes for the next turn as well, in the queue once the reply has ended", async () => {
    fireEvent.change(field(), { target: { value: "use tabs" } });
    await act(async () => fireEvent.keyDown(field(), { key: "Enter" }));
    await settle();
    const all = () => [...document.querySelectorAll("form li")].map((row) => row.getAttribute("aria-label") ?? row.textContent);
    const before = all();
    expect(before).toHaveLength(3);

    await clear();
    expect(screen.getByText("3 queued messages cleared")).toBeTruthy();
    await act(async () => fireEvent.click(undo()!));
    expect(all()).toEqual(before);

    await clear();
    await act(async () => turns[0].resolve({ content: "Done.", steps: [], stopped: false } as unknown as AgentResult));
    await settle();
    await act(async () => fireEvent.click(undo()!));
    await settle();
    expect(rows()).toEqual(["1. use tabs", "2. first", "3. second"]);
    expect(turns).toHaveLength(1);
  });

  it("goes after eight seconds, though the reply is still being written", async () => {
    vi.useFakeTimers();
    await clear();
    for (let second = 0; second < 7; second++) {
      act(() => void vi.advanceTimersByTime(1000));
      // Each queued message draws the app's frame again, as the running reply does.
      fireEvent.change(field(), { target: { value: `more ${second}` } });
      await act(async () => fireEvent.keyDown(field(), { key: "Enter", ctrlKey: true }));
    }
    expect(rows()).toHaveLength(7);
    expect(undo()).toBeTruthy();
    act(() => void vi.advanceTimersByTime(1500));
    expect(undo()).toBeNull();
  });
});

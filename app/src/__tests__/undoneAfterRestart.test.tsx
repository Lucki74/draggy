// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import AssistantTurn from "../chat/AssistantTurn";
import { defaultSettings } from "../app/settings";
import App from "../App";
import { SETTINGS_KEY } from "../storage";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import type { ChatSession, Message, SearchStep } from "../types";

/** Written by `an_undone_edit_stays_undone_after_a_restart_and_a_second_undo_changes_nothing` in `src-tauri/src/agent/chats/tests.rs`. */
const SAVED = path.resolve(import.meta.dirname, "../../../shared/fixtures/agentevents/edit-undone-saved.json");
const reply = (JSON.parse(fs.readFileSync(SAVED, "utf8")) as { cases: { expected: Message }[] }).cases[0].expected;
const checkpoint = reply.steps?.find((step) => step.type === "edit_file")?.checkpointId;
const chat: ChatSession = {
  id: "chat-1",
  title: "Notes",
  messages: [{ id: "u1", role: "user", content: "Change a.txt" }, reply],
  updatedAt: 1,
  isGenerating: false,
};

describe("an edit's row after the app restarts", () => {
  let revert: ReturnType<typeof vi.fn>;
  let checkpointStatus: ReturnType<typeof vi.fn>;
  /** The checkpoints the store still holds. An undo deletes its checkpoint. */
  let held: number[];

  beforeEach(() => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    installFakeDraggyApi();
    const bridge = window.draggy as unknown as Record<string, Record<string, unknown>>;
    revert = vi.fn(async () => ({ success: false, error: "There is no such change to undo." }));
    const checkpointsHeld = async (ids: number[]) => ({ success: true, held: ids.filter((id) => held.includes(id)) });
    // The rewind preview's call reads every changed file, so a reply must never make it.
    checkpointStatus = vi.fn(async () => {
      throw new Error("a reply asked for the hashes");
    });
    Object.assign(bridge.files, { revert, checkpointsHeld, checkpointStatus });
    Object.assign(bridge.db, { loadChats: async () => ({ success: true, chats: [chat] }), saveChat: async () => ({ success: true }) });
  });

  afterEach(() => {
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  async function openRow() {
    render(<App />);
    fireEvent.click(await screen.findByText("Notes"));
    const fold = await screen.findByTestId("process-fold");
    fireEvent.click(within(fold).getAllByRole("button")[0]);
  }

  it("reads Undone when the change was undone before the restart", async () => {
    expect(checkpoint).toEqual(expect.any(Number));
    held = [];
    await openRow();
    const row = await screen.findByRole("button", { name: "Undone" });
    expect((row as HTMLButtonElement).disabled).toBe(true);
    expect(screen.queryByRole("button", { name: "Undo" })).toBeNull();
    fireEvent.click(row);
    expect(revert).not.toHaveBeenCalled();
    expect(checkpointStatus).not.toHaveBeenCalled();
  });

  it("still offers Undo when the store holds the change", async () => {
    held = [checkpoint!];
    await openRow();
    fireEvent.click(await screen.findByRole("button", { name: "Undo" }));
    expect(revert.mock.calls).toEqual([[checkpoint]]);
  });
});

describe("how often a reply asks the store", () => {
  let asked: number[][];

  beforeEach(() => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    installFakeDraggyApi();
    asked = [];
    const bridge = window.draggy as unknown as Record<string, Record<string, unknown>>;
    const checkpointsHeld = async (ids: number[]) => {
      asked.push(ids);
      return { success: true, held: ids };
    };
    Object.assign(bridge.files, { checkpointsHeld, revert: async () => ({ success: false, error: "denied" }) });
  });

  afterEach(() => {
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  const settle = () => new Promise((resolve) => setTimeout(resolve, 50));
  const edit = (id: number): SearchStep => ({ ...reply.steps![0], id: `s${id}`, checkpointId: id });

  it("asks once per reply on open, and not again on unfolding or after a refused Undo re-renders the app", async () => {
    const replies = [1, 2, 3].flatMap((id): Message[] => [
      { id: `u${id}`, role: "user", content: `Change ${id}` },
      { ...reply, id: `r${id}`, steps: [edit(id)] },
    ]);
    const many: ChatSession = { ...chat, messages: replies };
    const bridge = window.draggy as unknown as Record<string, Record<string, unknown>>;
    Object.assign(bridge.db, { loadChats: async () => ({ success: true, chats: [many] }), saveChat: async () => ({ success: true }) });
    render(<App />);
    fireEvent.click(await screen.findByText("Notes"));
    await waitFor(() => expect(asked).toHaveLength(3));
    await settle();
    expect(asked.map(([id]) => id).sort()).toEqual([1, 2, 3]);
    for (const fold of screen.getAllByTestId("process-fold")) fireEvent.click(within(fold).getAllByRole("button")[0]);
    fireEvent.click(screen.getAllByRole("button", { name: "Undo" })[0]);
    await screen.findByText("denied");
    await settle();
    expect(asked).toHaveLength(3);
  });

  it("does not ask while its turn runs, asks once when it ends, and not again for a new undo function", async () => {
    const turn = (steps: SearchStep[], isGenerating: boolean, onRevert: () => Promise<boolean>) => (
      <AssistantTurn msg={reply} displayMsg={reply} idx={1} text={reply.content} steps={steps} live isGenerating={isGenerating}
        isLast onRegenerate={() => undefined} onSwitchVersion={() => undefined} copiedIndex={null} copyToClipboard={() => undefined}
        settings={defaultSettings} onRevert={onRevert} totalVersions={1} currentVersionIndex={0} t={(key) => key} />
    );
    const view = render(turn([edit(1)], true, async () => true));
    view.rerender(turn([edit(1), edit(2)], true, async () => true));
    await settle();
    expect(asked).toEqual([]);
    view.rerender(turn([edit(1), edit(2)], false, async () => true));
    await waitFor(() => expect(asked).toEqual([[1, 2]]));
    view.rerender(turn([edit(1), edit(2)], false, async () => true));
    await settle();
    expect(asked).toEqual([[1, 2]]);
  });
});

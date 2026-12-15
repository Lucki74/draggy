// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import App from "../App";
import { SETTINGS_KEY } from "../storage";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import type { ChatSession, CheckpointState, Message } from "../types";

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
  /** The checkpoints the store still holds. An undo deletes its checkpoint. */
  let held: number[];

  beforeEach(() => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    installFakeDraggyApi();
    const bridge = window.draggy as unknown as Record<string, Record<string, unknown>>;
    revert = vi.fn(async () => ({ success: false, error: "There is no such change to undo." }));
    const checkpointStatus = async (ids: number[]) => ({
      success: true,
      states: ids.filter((id) => held.includes(id)).map((id) => ({ id }) as CheckpointState),
    });
    Object.assign(bridge.files, { revert, checkpointStatus });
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
  });

  it("still offers Undo when the store holds the change", async () => {
    held = [checkpoint!];
    await openRow();
    fireEvent.click(await screen.findByRole("button", { name: "Undo" }));
    expect(revert.mock.calls).toEqual([[checkpoint]]);
  });
});

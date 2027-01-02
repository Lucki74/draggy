// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "../App";
import { forgetOpenEdits } from "../chat/openEdits";
import { SETTINGS_KEY } from "../storage";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";
import type { ChatSession, CheckpointState } from "../types";

const step = (id: number) => ({ id: `s${id}`, type: "edit_file" as const, content: "", checkpointId: id, isComplete: true });
const chat: ChatSession = {
  id: "c1",
  title: "Refactor",
  messages: [
    { id: "u1", role: "user", content: "rename it" },
    { id: "a1", role: "assistant", content: "renamed", textContent: "renamed", steps: [step(1), step(2), step(3)] },
  ],
  updatedAt: 1,
  isGenerating: false,
};
const state = (id: number, path: string, beforeHash: string | null): CheckpointState => ({
  id, path, action: "write", from: null, beforeHash, afterHash: `after${id}`, disk: `after${id}`, fromDisk: null, blocked: null,
});

describe("saving an edit in the app", () => {
  let revert: ReturnType<typeof vi.fn>;
  let checkpointStatus: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    installFakeDraggyApi();
    const bridge = window.draggy as unknown as Record<string, Record<string, unknown>>;
    revert = vi.fn(async (id: number) => ({ success: true, id }));
    checkpointStatus = vi.fn(async () => ({
      success: true,
      states: [state(1, "/p/a.ts", "a0"), state(2, "/p/b.ts", "b0"), state(3, "/p/new.ts", null)],
    }));
    Object.assign(bridge.files, { revert, checkpointStatus });
    Object.assign(bridge.db, { loadChats: async () => ({ success: true, chats: [chat] }), saveChat: async () => ({ success: true }) });
  });

  afterEach(() => {
    cleanup();
    forgetOpenEdits("c1");
    clearFakeDraggyApi();
    localStorage.clear();
  });

  async function sendEdit() {
    render(<App />);
    fireEvent.click(await screen.findByText("Refactor", {}, FIRST_LOAD));
    fireEvent.click(await screen.findByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Edit" }), { target: { value: "rename it better" } });
    // The message box has a Send button too.
    const editBox = screen.getByRole("textbox", { name: "Edit" }).parentElement!;
    fireEvent.click(within(editBox).getByRole("button", { name: "Send" }));
    return screen.findByRole("dialog");
  }

  async function expectEditKept() {
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const box = screen.getByRole("textbox", { name: "Edit" }) as HTMLTextAreaElement;
    expect(box.value).toBe("rename it better");
    expect(box.disabled).toBe(false);
    expect(screen.getByText("renamed")).toBeTruthy();
  }

  it("keeps the typed edit when the rewind is cancelled", async () => {
    const dialog = await sendEdit();
    await within(dialog).findByText("/p/new.ts");
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await expectEditKept();
    expect(revert).not.toHaveBeenCalled();
  });

  it("keeps the typed edit when the rewind is dismissed with Escape", async () => {
    const dialog = await sendEdit();
    await within(dialog).findByText("/p/new.ts");
    fireEvent.keyDown(document.activeElement ?? dialog, { key: "Escape" });
    await expectEditKept();
    expect(revert).not.toHaveBeenCalled();
  });

  it("keeps the typed edit when the rewind is refused", async () => {
    revert.mockImplementation(async () => ({ success: false, error: "denied" }));
    const dialog = await sendEdit();
    fireEvent.click(await within(dialog).findByRole("button", { name: "Rewind" }));
    await within(dialog).findByText("denied");
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await expectEditKept();
  });

  it("keeps the typed edit when the rewind stops partway", async () => {
    revert.mockImplementation(async (id: number) => (id === 3 ? { success: true, id } : { success: false, error: "denied" }));
    const dialog = await sendEdit();
    fireEvent.click(await within(dialog).findByRole("button", { name: "Rewind" }));
    await within(dialog).findByText("denied");
    expect(within(dialog).getByText("Already restored: /p/new.ts")).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await expectEditKept();
  });

  it("rewinds the files through the rewind preview, then sends the new wording", async () => {
    const dialog = await sendEdit();
    expect(within(dialog).getByText("/p/new.ts")).toBeTruthy();
    expect(revert).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Rewind" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(revert.mock.calls).toEqual([[3], [2], [1]]);
    expect(await screen.findByText("rename it better")).toBeTruthy();
    expect(screen.queryByText("renamed")).toBeNull();
    expect(screen.queryByRole("textbox", { name: "Edit" })).toBeNull();
    expect(screen.getAllByText("rename it better")).toHaveLength(1);
  });
});

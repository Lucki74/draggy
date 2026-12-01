// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { RewindDialog } from "../chat/RewindDialog";
import type { CheckpointState, Message } from "../types";

const t = (key: string) => key;
const messages: Message[] = [
  { id: "u1", role: "user", content: "go" },
  { id: "a1", role: "assistant", content: "done", steps: [{ id: "s1", type: "edit_file", content: "", checkpointId: 1 }, { id: "s2", type: "edit_file", content: "", checkpointId: 2 }] },
];

function stubFiles(states: CheckpointState[]) {
  const revert = vi.fn(async () => ({ success: true }));
  const checkpointStatus = vi.fn(async () => ({ success: true, states }));
  (window as unknown as { draggy: unknown }).draggy = { files: { revert, checkpointStatus } };
  return { revert, checkpointStatus };
}

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("RewindDialog", () => {
  it("asks to overwrite a file edited outside the chat, then reverts the plan and cuts", async () => {
    const files = stubFiles([
      { id: 1, path: "/p/a.ts", action: "write", from: null, changedOutside: false },
      { id: 2, path: "/p/b.ts", action: "write", from: null, changedOutside: true },
    ]);
    const onRewound = vi.fn();
    render(<RewindDialog request={{ messages, index: 0 }} onRewound={onRewound} onClose={() => {}} t={t} />);
    const apply = await screen.findByRole("button", { name: "rewindOverwrite" });
    expect(screen.getByText("rewindChangedOutside")).toBeTruthy();
    expect(screen.getByText("rewindOverwriteWarning")).toBeTruthy();
    expect(files.checkpointStatus).toHaveBeenCalledWith([1, 2]);
    fireEvent.click(apply);
    await waitFor(() => expect(onRewound).toHaveBeenCalledWith(0));
    expect(files.revert.mock.calls).toEqual([[2], [1]]);
  });

  it("offers a plain rewind when nothing changed outside", async () => {
    stubFiles([{ id: 1, path: "/p/a.ts", action: "write", from: null, changedOutside: false }]);
    render(<RewindDialog request={{ messages, index: 0 }} onRewound={() => {}} onClose={() => {}} t={t} />);
    expect(await screen.findByRole("button", { name: "rewindApply" })).toBeTruthy();
    expect(screen.queryByText("rewindOverwriteWarning")).toBeNull();
  });
});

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
const state = (id: number, path: string, disk: string): CheckpointState => ({
  id,
  path,
  action: "write",
  from: null,
  beforeHash: "old",
  afterHash: "new",
  disk,
  fromDisk: null,
  blocked: null,
});

function stubFiles(...answers: CheckpointState[][]) {
  const revert = vi.fn(async (id: number) => ({ success: true, id }));
  let call = 0;
  const checkpointStatus = vi.fn(async () => ({ success: true, states: answers[Math.min(call++, answers.length - 1)] }));
  (window as unknown as { draggy: unknown }).draggy = { files: { revert, checkpointStatus } };
  return { revert, checkpointStatus };
}

function open(overrides: Partial<Parameters<typeof RewindDialog>[0]> = {}) {
  const onRewound = vi.fn(() => true);
  render(<RewindDialog request={{ messages, index: 0 }} busy={() => false} onRewound={onRewound} onClose={() => {}} t={t} {...overrides} />);
  return onRewound;
}

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("RewindDialog", () => {
  it("asks to overwrite a file edited outside the chat, then reverts the plan and cuts", async () => {
    const files = stubFiles([state(1, "/p/a.ts", "new"), state(2, "/p/b.ts", "hand")]);
    const onRewound = open();
    const apply = await screen.findByRole("button", { name: "rewindOverwrite" });
    expect(screen.getByText("rewindChangedOutside")).toBeTruthy();
    expect(screen.getByText("rewindOverwriteWarning")).toBeTruthy();
    expect(screen.getByText("rewindToolsOnly")).toBeTruthy();
    expect(files.checkpointStatus).toHaveBeenCalledWith([1, 2]);
    fireEvent.click(apply);
    await waitFor(() => expect(onRewound).toHaveBeenCalledWith(0));
    expect(files.revert.mock.calls).toEqual([[2], [1]]);
  });

  it("offers a plain rewind when nothing changed outside", async () => {
    stubFiles([state(1, "/p/a.ts", "new")]);
    open();
    expect(await screen.findByRole("button", { name: "rewindApply" })).toBeTruthy();
    expect(screen.queryByText("rewindOverwriteWarning")).toBeNull();
  });

  it("shows the new plan and touches nothing when the files changed since the preview", async () => {
    const files = stubFiles([state(1, "/p/a.ts", "new")], [state(1, "/p/a.ts", "hand")]);
    const onRewound = open();
    fireEvent.click(await screen.findByRole("button", { name: "rewindApply" }));
    expect(await screen.findByText("rewindChanged")).toBeTruthy();
    expect(screen.getByText("rewindChangedOutside")).toBeTruthy();
    expect(files.revert).not.toHaveBeenCalled();
    expect(onRewound).not.toHaveBeenCalled();
  });

  it("refuses up front when a change can no longer be undone", async () => {
    stubFiles([{ ...state(1, "/p/a.ts", "new"), blocked: "The earlier version is no longer stored." }]);
    open();
    expect(await screen.findByText("rewindBlockedWarning")).toBeTruthy();
    expect((screen.getByRole("button", { name: "rewindApply" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("touches nothing while a turn runs", async () => {
    const files = stubFiles([state(1, "/p/a.ts", "new")]);
    open({ busy: () => true });
    fireEvent.click(await screen.findByRole("button", { name: "rewindApply" }));
    expect(await screen.findByText("rewindBusy")).toBeTruthy();
    expect(screen.queryByText("rewindFailed")).toBeNull();
    expect(files.revert).not.toHaveBeenCalled();
  });

  it("reports a rejected revert with the files already restored, and frees the buttons", async () => {
    const files = stubFiles([state(1, "/p/a.ts", "new"), state(2, "/p/b.ts", "new")]);
    files.revert.mockImplementation(async (id: number) => (id === 1 ? { success: false, error: "disk full", id } : { success: true, id }));
    const onRewound = open();
    fireEvent.click(await screen.findByRole("button", { name: "rewindApply" }));
    expect(await screen.findByText("rewindFailed")).toBeTruthy();
    expect(screen.getByText("disk full")).toBeTruthy();
    expect(screen.getByText(/rewindRestored \/p\/b\.ts/)).toBeTruthy();
    expect((screen.getByRole("button", { name: "cancel" }) as HTMLButtonElement).disabled).toBe(false);
    expect(onRewound).not.toHaveBeenCalled();
  });

  it("keeps the file name of a long path, cutting its start", async () => {
    const long = `/home/someone/projects/${"deep/".repeat(12)}settings.json`;
    stubFiles([state(1, long, "new")]);
    open();
    const shown = await screen.findByTitle(long);
    expect(shown.textContent?.startsWith("…")).toBe(true);
    expect(shown.textContent?.endsWith("settings.json")).toBe(true);
  });
});

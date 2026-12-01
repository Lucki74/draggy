import { describe, expect, it, vi } from "vitest";
import { applyRewind, buildRewindPlan, rewindCheckpointIds, rewindFiles } from "../chat/rewind";
import type { CheckpointState, Message, SearchStep } from "../types";

const user = (id: string): Message => ({ id, role: "user", content: id });
const edit = (id: string, checkpointId: number): SearchStep => ({ id, type: "edit_file", content: id, checkpointId });
const reply = (id: string, steps: SearchStep[]): Message => ({ id, role: "assistant", content: id, steps });
const state = (id: number, path: string, extra: Partial<CheckpointState> = {}): CheckpointState => ({
  id,
  path,
  action: "write",
  from: null,
  changedOutside: false,
  ...extra,
});

const child: SearchStep = {
  id: "c",
  type: "subagent",
  content: "child",
  subagent: { task: "t", label: "t", status: "done", readOnly: false, toolCount: 1, steps: [edit("c1", 5)] },
};
const chat = [user("u1"), reply("a1", [edit("e1", 1)]), user("u2"), reply("a2", [edit("e2", 2), edit("e3", 3), child]), user("u3"), reply("a3", [edit("e4", 4)])];

describe("rewind plan", () => {
  it("collects the changes after the message, nested children included", () => {
    expect(rewindCheckpointIds(chat, 2)).toEqual([2, 3, 5, 4]);
    expect(rewindCheckpointIds(chat, 0)).toEqual([1, 2, 3, 5, 4]);
  });

  it("orders changes newest first so repeated edits end at the oldest before-state", () => {
    const plan = buildRewindPlan(chat, 2, [state(2, "a.ts"), state(3, "a.ts"), state(4, "b.ts"), state(5, "c.ts"), state(1, "a.ts")]);
    expect(plan?.cutAt).toBe(2);
    expect(plan?.operations.map((op) => op.checkpointId)).toEqual([5, 4, 3, 2]);
    expect(rewindFiles(plan!)).toEqual([
      { path: "c.ts", changes: 1, changedOutside: false },
      { path: "b.ts", changes: 1, changedOutside: false },
      { path: "a.ts", changes: 2, changedOutside: false },
    ]);
  });

  it("leaves out changes already undone", () => {
    const plan = buildRewindPlan(chat, 2, [state(3, "a.ts")]);
    expect(plan?.operations.map((op) => op.checkpointId)).toEqual([3]);
  });

  it("flags an outside edit only on the newest change to each path", () => {
    const plan = buildRewindPlan(chat, 2, [state(2, "a.ts", { changedOutside: true }), state(3, "a.ts", { changedOutside: true })]);
    expect(plan?.operations.map((op) => op.changedOutside)).toEqual([true, false]);
    expect(rewindFiles(plan!)[0].changedOutside).toBe(true);
  });

  it("does not flag the source of a later move as edited outside", () => {
    const plan = buildRewindPlan(chat, 2, [
      state(2, "new.ts", { changedOutside: true }),
      state(3, "moved.ts", { action: "move", from: "new.ts" }),
    ]);
    expect(plan?.operations.map((op) => [op.checkpointId, op.changedOutside])).toEqual([[3, false], [2, false]]);
  });

  it("is null for anything but a user message", () => {
    expect(buildRewindPlan(chat, 1, [])).toBeNull();
    expect(buildRewindPlan(chat, 99, [])).toBeNull();
  });
});

describe("applyRewind", () => {
  it("reverts in plan order and stops at the first failure", async () => {
    const plan = buildRewindPlan(chat, 0, [state(1, "a"), state(2, "b"), state(3, "c")])!;
    const revert = vi.fn(async (id: number) => ({ success: id !== 2, error: id === 2 ? "gone" : undefined }));
    expect(await applyRewind(plan, revert)).toEqual({ success: false, error: "gone" });
    expect(revert.mock.calls.map(([id]) => id)).toEqual([3, 2]);
  });
});

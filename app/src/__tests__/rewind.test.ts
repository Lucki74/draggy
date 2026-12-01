import { describe, expect, it, vi } from "vitest";
import { applyRewind, buildRewindPlan, rewindCheckpointIds, rewindCut, rewindFiles, samePlan } from "../chat/rewind";
import { editAt, MAX_VERSIONS, retryAt } from "../agent/turnHistory";
import type { CheckpointState, Message, SearchStep } from "../types";

const MOVED_AWAY = "rewindMovedAway";
const user = (id: string): Message => ({ id, role: "user", content: id });
const edit = (id: string, checkpointId: number): SearchStep => ({ id, type: "edit_file", content: id, checkpointId });
const reply = (id: string, steps: SearchStep[]): Message => ({ id, role: "assistant", content: id, steps });

/** A write that turned `before` into `after`, with the disk still holding `after` unless told otherwise. */
const write = (id: number, path: string, before: string | null, after: string | null, extra: Partial<CheckpointState> = {}): CheckpointState => ({
  id,
  path,
  action: "write",
  from: null,
  beforeHash: before,
  afterHash: after,
  disk: after,
  fromDisk: null,
  blocked: null,
  ...extra,
});
const move = (id: number, from: string, path: string, hash: string | null, extra: Partial<CheckpointState> = {}): CheckpointState => ({
  id,
  path,
  action: "move",
  from,
  beforeHash: null,
  afterHash: hash,
  disk: hash ?? "folder",
  fromDisk: null,
  blocked: null,
  ...extra,
});

const child: SearchStep = {
  id: "c",
  type: "subagent",
  content: "child",
  subagent: { task: "t", label: "t", status: "done", readOnly: false, toolCount: 1, steps: [edit("c1", 5)] },
};
const chat = [user("u1"), reply("a1", [edit("e1", 1)]), user("u2"), reply("a2", [edit("e2", 2), edit("e3", 3), child]), user("u3"), reply("a3", [edit("e4", 4)])];
const flags = (states: CheckpointState[], messages: Message[] = chat, index = 0) =>
  buildRewindPlan(messages, index, states, MOVED_AWAY)!.operations.map((op) => [op.checkpointId, op.changedOutside]);

describe("rewind checkpoints", () => {
  it("collects the changes after the message, nested children included", () => {
    expect(rewindCheckpointIds(chat, 2)).toEqual([2, 3, 5, 4]);
    expect(rewindCheckpointIds(chat, 0)).toEqual([1, 2, 3, 5, 4]);
  });

  it("collects a regenerated reply's older version, not only the one shown", () => {
    const regenerated = retryAt([user("u1"), reply("old", [edit("e1", 1)])], 1)!;
    regenerated[1] = { ...regenerated[1], steps: [edit("e2", 2)] };
    expect(rewindCheckpointIds(regenerated, 0).sort()).toEqual([1, 2]);
  });

  it("collects the branch an edited later message left behind", () => {
    const first = [user("u1"), reply("a1", []), user("u2"), reply("a2", [edit("e1", 1)])];
    const edited = editAt(first, 2, "reworded")!;
    edited.push(reply("a2b", [edit("e2", 2)]));
    expect(rewindCheckpointIds(edited, 0).sort()).toEqual([1, 2]);
    expect(rewindCheckpointIds(edited, 2).sort()).toEqual([1, 2]);
  });
});

describe("rewind plan", () => {
  it("orders changes newest first so repeated edits end at the oldest before-state", () => {
    const plan = buildRewindPlan(chat, 2, [write(2, "a.ts", "h0", "h1", { disk: "h2" }), write(3, "a.ts", "h1", "h2"), write(4, "b.ts", null, "h4"), write(5, "c.ts", null, "h5"), write(1, "a.ts", null, "h0")], MOVED_AWAY);
    expect(plan?.cutAt).toBe(2);
    expect(plan?.operations.map((op) => op.checkpointId)).toEqual([5, 4, 3, 2]);
    expect(rewindFiles(plan!)).toEqual([
      { path: "c.ts", changes: 1, changedOutside: false, blocked: null },
      { path: "b.ts", changes: 1, changedOutside: false, blocked: null },
      { path: "a.ts", changes: 2, changedOutside: false, blocked: null },
    ]);
  });

  it("leaves out changes already undone", () => {
    expect(buildRewindPlan(chat, 2, [write(3, "a.ts", "h1", "h2")], MOVED_AWAY)?.operations.map((op) => op.checkpointId)).toEqual([3]);
  });

  it("flags a file whose disk differs from the newest change", () => {
    expect(flags([write(2, "a.ts", "h0", "h1", { disk: "hand" }), write(3, "a.ts", "h1", "h2", { disk: "hand" })])).toEqual([
      [3, true],
      [2, false],
    ]);
  });

  it("flags a hand edit made between two agent edits of one file", () => {
    expect(flags([write(2, "a.ts", "h0", "h1", { disk: "h2" }), write(3, "a.ts", "hand", "h2")])).toEqual([
      [3, false],
      [2, true],
    ]);
  });

  it("flags a moved file edited by hand after the move", () => {
    const states = [write(2, "a.txt", "h0", "h1", { disk: null }), move(3, "a.txt", "b.txt", "h1", { disk: "hand" })];
    expect(flags(states)).toEqual([
      [3, true],
      [2, false],
    ]);
    expect(rewindFiles(buildRewindPlan(chat, 0, states, MOVED_AWAY)!).find((file) => file.path === "b.txt")?.changedOutside).toBe(true);
  });

  it("follows an untouched file through its move without a flag", () => {
    expect(flags([write(2, "a.txt", "h0", "h1", { disk: null }), move(3, "a.txt", "b.txt", "h1")])).toEqual([
      [3, false],
      [2, false],
    ]);
  });

  it("accepts a folder move and flags a moved file recorded without a hash", () => {
    expect(flags([move(2, "src", "lib", null)])).toEqual([[2, false]]);
    expect(flags([move(2, "a.txt", "b.txt", null, { disk: "h1" })])).toEqual([[2, true]]);
  });

  it("flags a move whose source was taken again, since moving back would replace it", () => {
    expect(flags([move(2, "a.txt", "b.txt", "h1", { fromDisk: "new" })])).toEqual([[2, true]]);
  });

  it("refuses a change that cannot be undone, and a move whose file is gone", () => {
    const plan = buildRewindPlan(chat, 0, [write(2, "a.ts", "h0", "h1", { blocked: "The earlier version is no longer stored." }), move(3, "c", "d", "h3", { disk: null })], MOVED_AWAY)!;
    expect(plan.operations.map((op) => op.blocked)).toEqual([MOVED_AWAY, "The earlier version is no longer stored."]);
  });

  it("tells a fresh check apart from the preview it replaces", () => {
    const states = [write(2, "a.ts", "h0", "h1")];
    expect(samePlan(buildRewindPlan(chat, 0, states, MOVED_AWAY), buildRewindPlan(chat, 0, states, MOVED_AWAY))).toBe(true);
    expect(samePlan(buildRewindPlan(chat, 0, states, MOVED_AWAY), buildRewindPlan(chat, 0, [write(2, "a.ts", "h0", "h1", { disk: "hand" })], MOVED_AWAY))).toBe(false);
  });

  it("is null for anything but a user message", () => {
    expect(buildRewindPlan(chat, 1, [], MOVED_AWAY)).toBeNull();
    expect(buildRewindPlan(chat, 99, [], MOVED_AWAY)).toBeNull();
  });
});

describe("applyRewind", () => {
  const plan = buildRewindPlan(chat, 0, [write(1, "a", null, "x"), write(2, "b", null, "y"), write(3, "c", null, "z")], MOVED_AWAY)!;

  it("reverts in plan order, stops at the first failure and lists what it restored", async () => {
    const revert = vi.fn(async (id: number) => ({ success: id !== 2, error: id === 2 ? "gone" : undefined }));
    expect(await applyRewind(plan, revert, () => false)).toEqual({ success: false, busy: false, error: "gone", restored: ["c"] });
    expect(revert.mock.calls.map(([id]) => id)).toEqual([3, 2]);
  });

  it("stops once a turn starts", async () => {
    let turns = false;
    const revert = vi.fn(async () => {
      turns = true;
      return { success: true };
    });
    expect(await applyRewind(plan, revert, () => turns)).toEqual({ success: false, busy: true, restored: ["c"] });
    expect(revert).toHaveBeenCalledTimes(1);
  });
});

describe("rewindCut", () => {
  it("leaves a user message with no reply as it is", () => {
    const messages = [user("u1")];
    expect(rewindCut(messages, 0)).toBe(messages);
  });

  it("loses no branch when a rewind and a retry follow nine versions", () => {
    const versions = Array.from({ length: MAX_VERSIONS - 1 }, (_, at) => ({ content: `v${at}`, tail: [user(`t${at}`)] }));
    const rewound = rewindCut([user("u1"), { ...reply("a1", []), versions }, user("u2")], 0)!;
    const retried = retryAt(rewound, 1)!;
    expect(retried[1].versions?.map((version) => version.content)).toEqual([...versions.map((version) => version.content), "a1"]);
    expect(retried[1].versions?.map((version) => version.tail?.[0]?.id)).toEqual([...versions.map((_, at) => `t${at}`), "u2"]);
  });
});

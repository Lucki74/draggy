import type { CheckpointState, Message, SearchStep } from "../types";
import { logSwallow } from "../logger";
import { MAX_VERSIONS, retryAt, shownSlot, switchAt } from "../agent/turnHistory";

/** One recorded change to undo, in the order the rewind undoes them. */
export interface RewindOperation {
  checkpointId: number;
  path: string;
  action: CheckpointState["action"];
  /** Undoing this change overwrites something made outside the chat, or cannot prove it does not. */
  changedOutside: boolean;
  /** Why this change cannot be undone now. The rewind is refused while any change has one. */
  blocked: string | null;
}

/** What rewinding to a user message does: the changes undone, newest first, and where the chat is cut. */
export interface RewindPlan {
  /** Index of the user message whose reply becomes a blank stopped one, the old replies behind its version arrows. */
  cutAt: number;
  operations: RewindOperation[];
}

/** What `CheckpointState.disk` holds for a folder. */
const FOLDER = "folder";

function stepCheckpoints(steps: SearchStep[] | undefined): number[] {
  return (steps ?? []).flatMap((step) => [
    ...(step.checkpointId !== undefined ? [step.checkpointId] : []),
    ...stepCheckpoints(step.subagent?.steps),
  ]);
}

/** Every version of a message and the branches behind each, since any of them may have changed files. */
function messageCheckpoints(message: Message): number[] {
  return [
    ...stepCheckpoints(message.steps),
    ...(message.versions ?? []).flatMap((version) => [...stepCheckpoints(version.steps), ...tailCheckpoints(version.tail)]),
    ...tailCheckpoints(message.tail),
  ];
}

function tailCheckpoints(tail: Message[] | undefined): number[] {
  return (tail ?? []).flatMap(messageCheckpoints);
}

/** The changes recorded after the user message at `index`, in every version and branch, its own old wordings' included. */
export function rewindCheckpointIds(messages: Message[], index: number): number[] {
  const target = messages[index];
  const own = target ? [...(target.versions ?? []).flatMap((version) => tailCheckpoints(version.tail)), ...tailCheckpoints(target.tail)] : [];
  return [...new Set([...own, ...tailCheckpoints(messages.slice(index + 1))])];
}

/** Whether `found` is what the change left at its path. A move recorded without a hash proves only a folder. */
function leftIntact(state: CheckpointState, found: string | null): boolean {
  if (state.action === "move") return state.afterHash ? found === state.afterHash : found === FOLDER;
  return found === state.afterHash;
}

/** Null when `index` is not a user message. Walks each path newest to oldest: the disk must hold the newest
 * change's result, and each older change's result must be what the next one started from. */
export function buildRewindPlan(messages: Message[], index: number, states: CheckpointState[], movedAway: string): RewindPlan | null {
  if (messages[index]?.role !== "user" || messages[index].notice) return null;
  const wanted = new Set(rewindCheckpointIds(messages, index));
  const ordered = states.filter((state) => wanted.has(state.id)).sort((a, b) => b.id - a.id);

  // What each path holds once the newer changes are undone; a path not here still holds what is on disk.
  const expected = new Map<string, string | null>();
  const holds = (path: string, disk: string | null) => (expected.has(path) ? (expected.get(path) ?? null) : disk);
  const operations = ordered.map((state): RewindOperation => {
    const found = holds(state.path, state.disk);
    let changedOutside = !leftIntact(state, found);
    let blocked = state.blocked;
    if (state.action === "move" && state.from !== null) {
      if (found === null) blocked ??= movedAway;
      // Moving back onto something now at the source would replace it.
      if (holds(state.from, state.fromDisk) !== null) changedOutside = true;
      expected.set(state.path, null);
      expected.set(state.from, state.afterHash ?? FOLDER);
    } else {
      expected.set(state.path, state.beforeHash);
    }
    return { checkpointId: state.id, path: state.path, action: state.action, changedOutside, blocked };
  });
  return { cutAt: index, operations };
}

/** Whether a fresh check found exactly the plan the preview showed. */
export function samePlan(a: RewindPlan | null, b: RewindPlan | null): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

export interface RewindFile {
  path: string;
  changes: number;
  changedOutside: boolean;
  blocked: string | null;
}

/** Each path once, in plan order, with whether any of its changes overwrites an outside edit or cannot be undone. */
export function rewindFiles(plan: RewindPlan): RewindFile[] {
  const files = new Map<string, RewindFile>();
  for (const op of plan.operations) {
    const file = files.get(op.path) ?? { path: op.path, changes: 0, changedOutside: false, blocked: null };
    files.set(op.path, {
      path: op.path,
      changes: file.changes + 1,
      changedOutside: file.changedOutside || op.changedOutside,
      blocked: file.blocked ?? op.blocked,
    });
  }
  return [...files.values()];
}

export type RewindOutcome = { success: true } | { success: false; busy: boolean; error?: string; restored: string[] };

/** Undoes the plan's changes in order and stops at the first failure, or once a turn starts, so nothing older is undone
 * out of turn. A failure lists the paths already restored. */
export async function applyRewind(
  plan: RewindPlan,
  revert: (checkpointId: number) => Promise<{ success: boolean; error?: string } | undefined>,
  busy: () => boolean,
): Promise<RewindOutcome> {
  const restored: string[] = [];
  for (const op of plan.operations) {
    if (busy()) return { success: false, busy: true, restored };
    let result: Awaited<ReturnType<typeof revert>>;
    try {
      result = await revert(op.checkpointId);
    } catch (error: unknown) {
      logSwallow("chat", error, "a thrown undo is reported like a refused one, with the files already restored");
      result = { success: false, error: error instanceof Error ? error.message : String(error) };
    }
    if (!result?.success) return { success: false, busy: false, error: result?.error, restored };
    if (!restored.includes(op.path)) restored.push(op.path);
  }
  return busy() ? { success: false, busy: true, restored } : { success: true };
}

/** A reply that wrote and did nothing, as stopping a turn before it answers leaves it. */
function isBlankStop(message: Message): boolean {
  return Boolean(message.stopped && !message.content?.trim() && !message.textContent?.trim() && !message.steps?.length);
}

/** The chat after rewinding to the user message at `index`: its reply becomes blank and stopped, as when a turn is
 * stopped before answering, with the old reply and what followed behind its version arrows. Null when that drops a version. */
export function rewindCut(messages: Message[], index: number): Message[] | null {
  const reply = messages[index + 1];
  if (messages[index]?.role !== "user") return null;
  if (!reply) return messages;
  if (reply.role !== "assistant") return null;

  // An earlier rewind left a blank reply with nothing after it: showing it again adds no duplicate version.
  const count = reply.versions?.length ?? 0;
  const blankTail = shownSlot(reply) === count ? messages.slice(index + 2) : (reply.tail ?? []);
  if (isBlankStop(reply) && blankTail.length === 0) return switchAt(messages, index + 1, count);

  if (count >= MAX_VERSIONS) return null;
  const next = retryAt(messages, index + 1);
  if (!next) return null;
  next[index + 1] = { ...next[index + 1], stopped: true };
  return next;
}

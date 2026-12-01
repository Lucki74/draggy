import type { CheckpointState, Message, SearchStep } from "../types";
import { shownMessage } from "../agent/turnHistory";

/** One recorded change to undo, in the order the rewind undoes them. */
export interface RewindOperation {
  checkpointId: number;
  path: string;
  action: CheckpointState["action"];
  /** The file was edited after this change, outside the chat, so undoing it overwrites that edit. */
  changedOutside: boolean;
}

/** What rewinding to a user message does: the changes undone, newest first, and where the chat is cut. */
export interface RewindPlan {
  /** Index of the user message that becomes the last one, with its replies moved behind its version arrows. */
  cutAt: number;
  operations: RewindOperation[];
}

function stepCheckpoints(steps: SearchStep[] | undefined): number[] {
  return (steps ?? []).flatMap((step) => [
    ...(step.checkpointId !== undefined ? [step.checkpointId] : []),
    ...stepCheckpoints(step.subagent?.steps),
  ]);
}

/** The changes recorded by the replies after the user message at `index`, as the chat shows them. */
export function rewindCheckpointIds(messages: Message[], index: number): number[] {
  return messages.slice(index + 1).flatMap((message) => stepCheckpoints(shownMessage(message).steps));
}

/** Null when `index` is not a user message. Undoing every change newest first leaves each file at its oldest
 * before-state, so several edits to one file need no merging. */
export function buildRewindPlan(messages: Message[], index: number, states: CheckpointState[]): RewindPlan | null {
  if (messages[index]?.role !== "user" || messages[index].notice) return null;
  const wanted = new Set(rewindCheckpointIds(messages, index));
  const ordered = states.filter((state) => wanted.has(state.id)).sort((a, b) => b.id - a.id);

  // Only the newest change to a path can be compared with the disk; older ones are judged after it is undone.
  const seen = new Set<string>();
  const operations = ordered.map((state): RewindOperation => {
    const newest = !seen.has(state.path);
    seen.add(state.path);
    if (state.from) seen.add(state.from);
    return { checkpointId: state.id, path: state.path, action: state.action, changedOutside: newest && state.changedOutside };
  });
  return { cutAt: index, operations };
}

/** Each path once, in plan order, with whether any of its changes would overwrite an outside edit. */
export function rewindFiles(plan: RewindPlan): { path: string; changes: number; changedOutside: boolean }[] {
  const files = new Map<string, { path: string; changes: number; changedOutside: boolean }>();
  for (const op of plan.operations) {
    const file = files.get(op.path) ?? { path: op.path, changes: 0, changedOutside: false };
    files.set(op.path, { ...file, changes: file.changes + 1, changedOutside: file.changedOutside || op.changedOutside });
  }
  return [...files.values()];
}

/** Undoes the plan's changes in order and stops at the first that fails, so nothing older is undone out of turn. */
export async function applyRewind(
  plan: RewindPlan,
  revert: (checkpointId: number) => Promise<{ success: boolean; error?: string } | undefined>,
): Promise<{ success: true } | { success: false; error?: string }> {
  for (const op of plan.operations) {
    const result = await revert(op.checkpointId);
    if (!result?.success) return { success: false, error: result?.error };
  }
  return { success: true };
}

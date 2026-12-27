import type { GitFileChange } from "../types";
import { parseDiff, type ParsedFileDiff } from "./diffParser";

/** Changed lines past which a file waits to be asked for, the same number the backend stops at. */
export const LONG_FILE_LINES = 2000;

/** How many lines are highlighted and built together, and how tall one is in pixels. */
export const LINES = { size: 100, rowHeight: 20 };

export const changedLines = (change: GitFileChange) => (change.added ?? 0) + (change.removed ?? 0);

/** A change's own patch as the views draw it. A file that turned into a link comes as two patches. */
export function patchOf(change: GitFileChange, diff: string): ParsedFileDiff {
  const parts = parseDiff(diff);
  return {
    oldPath: change.from ?? change.path,
    newPath: change.path,
    hunks: parts.flatMap((part) => part.hunks),
    added: change.added ?? 0,
    removed: change.removed ?? 0,
    created: change.kind === "added" || change.kind === "untracked",
    deleted: change.kind === "deleted",
  };
}

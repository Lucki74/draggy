import type { GitFileChange } from "../types";
import { parseDiff, type ParsedFileDiff } from "./diffParser";

/** Changed lines past which a file waits to be asked for, the same number the backend stops at. */
export const LONG_FILE_LINES = 2000;

/** How many lines of one file are drawn at once. */
export const DRAWN_LINES = 2000;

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

export const lineCount = (file: ParsedFileDiff) => file.hunks.reduce((sum, hunk) => sum + hunk.lines.length, 0);

/** The file cut after so many lines, so a very long one can be drawn in steps. */
export function firstLines(file: ParsedFileDiff, count: number): ParsedFileDiff {
  if (lineCount(file) <= count) return file;
  let left = count;
  const hunks = [];
  for (const hunk of file.hunks) {
    if (left <= 0) break;
    hunks.push(hunk.lines.length <= left ? hunk : { ...hunk, lines: hunk.lines.slice(0, left) });
    left -= hunk.lines.length;
  }
  return { ...file, hunks };
}

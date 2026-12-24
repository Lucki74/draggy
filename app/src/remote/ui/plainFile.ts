import type { ParsedFileDiff } from "../../diff/diffParser";

/** A whole file as unchanged lines, so one view shows files and diffs alike. */
export function plainFile(path: string, text: string): ParsedFileDiff {
  const lines = text.replace(/\r\n/g, "\n").replace(/\n$/, "").split("\n");
  return {
    oldPath: path,
    newPath: path,
    added: 0,
    removed: 0,
    hunks: [
      {
        header: "",
        oldStart: 1,
        oldCount: lines.length,
        newStart: 1,
        newCount: lines.length,
        lines: lines.map((line, index) => ({ kind: "context", text: line, beforeLine: index + 1, afterLine: index + 1 })),
      },
    ],
  };
}

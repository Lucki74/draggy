import { memo } from "react";
import type { DiffLine, ParsedFileDiff } from "./diffParser";
import { InBlocks } from "./InBlocks";
import { LINE_MARKS, LINE_TINTS, segmentStyle, useDiffHighlight, type Segment } from "./diffHighlight";

interface UnifiedDiffViewProps {
  fileDiff: ParsedFileDiff;
}

/** A line's code, highlighted when token runs are ready. */
export function LineCode({ line, runs, className = "" }: { line: DiffLine; runs?: Segment[]; className?: string }) {
  return (
    <span className={`flex-1 min-w-0 whitespace-pre-wrap [overflow-wrap:anywhere] text-text-primary ${className}`}>
      {runs && runs.length > 0
        ? runs.map((run, index) => (
            <span key={index} style={segmentStyle(run.classes)}>
              {run.text}
            </span>
          ))
        : line.text || " "}
    </span>
  );
}

/** How many lines are highlighted and built together, and how tall one is. */
export const LINES = { size: 100, rowHeight: 20 };

function Lines({ path, lines }: { path: string; lines: DiffLine[] }) {
  const runs = useDiffHighlight(path, lines);
  return lines.map((line, index) => (
    <div key={index} data-kind={line.kind} className={`flex items-start ${LINE_TINTS[line.kind]}`}>
      <span className={`w-10 flex-shrink-0 select-none pe-3 text-end text-[0.6875rem] ${LINE_MARKS[line.kind]}`}>
        {line.afterLine ?? line.beforeLine ?? ""}
      </span>
      <span className={`w-3 flex-shrink-0 select-none ${LINE_MARKS[line.kind]}`}>
        {line.kind === "added" ? "+" : line.kind === "removed" ? "-" : ""}
      </span>
      <LineCode line={line} runs={runs?.get(line)} className="pe-4" />
    </div>
  ));
}

/** One column of lines, each with its number and a tint for what changed. */
export const UnifiedDiffView = memo(function UnifiedDiffView({ fileDiff }: UnifiedDiffViewProps) {
  return (
    <div dir="ltr" className="font-mono text-[0.75rem] leading-5 select-text">
      {fileDiff.hunks.map((hunk, hunkIndex) => (
        <div key={hunkIndex}>
          {hunkIndex > 0 && (
            <div className="h-6 flex items-center ps-12 text-[0.6875rem] text-text-tertiary bg-surface-raised/50 select-none truncate">
              {hunk.header}
            </div>
          )}
          <InBlocks rows={hunk.lines} {...LINES}>
            {(lines) => <Lines path={fileDiff.newPath || fileDiff.oldPath} lines={lines} />}
          </InBlocks>
        </div>
      ))}
    </div>
  );
});

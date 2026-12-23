import type { DiffLine, ParsedFileDiff } from "../../diff/diffParser";
import { segmentStyle, useDiffHighlight } from "../../diff/diffHighlight";

interface CodeLinesProps {
  file: ParsedFileDiff;
}

/** Code that scrolls sideways instead of wrapping, which keeps its indentation readable on a phone. */
export function CodeLines({ file }: CodeLinesProps) {
  const runs = useDiffHighlight(file);
  const lineOf = (line: DiffLine, index: number) => (
    <div key={index} data-kind={line.kind}>
      <u>{line.afterLine ?? line.beforeLine}</u>
      {runs?.get(line)?.map((run, at) => (
        <span key={at} style={segmentStyle(run.classes)}>
          {run.text}
        </span>
      )) ?? line.text}
      {"\n"}
    </div>
  );
  return (
    <div className="r-code" tabIndex={0}>
      {file.hunks.map((hunk, index) => (
        <div key={index} className="r-hunk">
          {hunk.lines.map(lineOf)}
        </div>
      ))}
    </div>
  );
}

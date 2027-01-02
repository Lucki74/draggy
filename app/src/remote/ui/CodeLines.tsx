import type { DiffLine, ParsedFileDiff } from "../../diff/diffParser";
import { segmentStyle, useDiffHighlight } from "../../diff/diffHighlight";

interface CodeLinesProps {
  file: ParsedFileDiff;
}

function Hunk({ path, lines }: { path: string; lines: DiffLine[] }) {
  const runs = useDiffHighlight(path, lines);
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
  return <div className="r-hunk">{lines.map(lineOf)}</div>;
}

/** Code that scrolls sideways instead of wrapping, which keeps its indentation readable on a phone. */
export function CodeLines({ file }: CodeLinesProps) {
  return (
    <div className="r-code" tabIndex={0}>
      {file.hunks.map((hunk, index) => (
        <Hunk key={index} path={file.newPath || file.oldPath} lines={hunk.lines} />
      ))}
    </div>
  );
}

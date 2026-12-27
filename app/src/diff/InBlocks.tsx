import { useMemo, type ReactNode } from "react";
import InView from "../chat/InView";

/** Rows built together once there are very many of them, few enough for one frame. */
const BLOCK = 25;

interface InBlocksProps<Row> {
  /** The rows in the runs they belong to, such as the lines of each hunk. */
  groups: Row[][];
  /** Up to so many rows are all built at once, which scrolls best. */
  whole: number;
  /** How tall one row is, in pixels, until it was drawn once. */
  rowHeight: number;
  /** What stands above a group. */
  above?: (group: number) => ReactNode;
  children: (rows: Row[]) => ReactNode;
}

/** Rows of code or files. Of a very long run only the blocks near the view are built. */
export function InBlocks<Row>({ groups, whole, rowHeight, above, children }: InBlocksProps<Row>) {
  const inParts = groups.reduce((sum, rows) => sum + rows.length, 0) > whole;
  const blocks = useMemo(() => {
    const size = inParts ? BLOCK : whole;
    return groups.flatMap((rows, group) =>
      Array.from({ length: Math.ceil(rows.length / size) }, (_, part) => ({ group, part, rows: rows.slice(part * size, (part + 1) * size) })),
    );
  }, [groups, inParts, whole]);
  return blocks.map(({ group, part, rows }) => {
    const inside = (
      <>
        {part === 0 && above?.(group)}
        {children(rows)}
      </>
    );
    const key = `${group}-${part}`;
    return inParts ? (
      <InView key={key} estimatedHeight={rows.length * rowHeight}>
        {inside}
      </InView>
    ) : (
      <div key={key}>{inside}</div>
    );
  });
}

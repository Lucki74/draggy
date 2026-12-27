import { useMemo, type ReactNode } from "react";
import InView from "../chat/InView";

interface InBlocksProps<Row> {
  rows: Row[];
  /** How many rows are built together. */
  size: number;
  /** How tall one row is, in pixels, until it was drawn once. */
  rowHeight: number;
  children: (rows: Row[]) => ReactNode;
}

/** A long run of rows, of which only the blocks near the view are built. */
export function InBlocks<Row>({ rows, size, rowHeight, children }: InBlocksProps<Row>) {
  const blocks = useMemo(() => Array.from({ length: Math.ceil(rows.length / size) }, (_, index) => rows.slice(index * size, (index + 1) * size)), [rows, size]);
  if (blocks.length <= 1) return children(rows);
  return blocks.map((block, index) => (
    <InView key={index} estimatedHeight={block.length * rowHeight}>
      {children(block)}
    </InView>
  ));
}

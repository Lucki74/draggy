import type { ColourReader } from "../../canvas/colourReader";
import { blockStarts } from "../../canvas/codeBlocks";
import { highlightLines, type Highlighter, type Segment } from "../../diff/highlightLines";
import { logSwallow } from "../../logger";

/** Past this a file stays uncoloured, since reading its colours would hold up the page. */
const LONGEST_COLOURED = 100_000;

/** Stands in for `canvas/colourReader` in this bundle, which is one module and can start no worker. */
export function createColourReader(language: string, onColours: Parameters<typeof import("../../canvas/colourReader").createColourReader>[1]): ColourReader {
  let ended = false;
  let wanted: Parameters<ColourReader["read"]>[0] | null = null;
  let done: { text: string; lines: Segment[][] } | null = null;

  const run = async () => {
    const { refractor } = await import("refractor/all");
    const now = wanted;
    wanted = null;
    if (ended || !now) return;
    const highlighter = refractor as unknown as Highlighter;
    if (!highlighter.registered(language)) return;
    if (done?.text !== now.text) done = { text: now.text, lines: highlightLines(highlighter, language, now.text.split("\n")) };
    const { lines } = done;
    const starts = blockStarts(now.blocks);
    onColours(now.blocks, new Map(now.blocks.map(({ id, lineCount }, index) => [id, lines.slice(starts[index], starts[index] + lineCount)])));
  };

  return {
    read(next) {
      if (next.text.length > LONGEST_COLOURED || done?.text === next.text) return;
      const waits = wanted !== null;
      wanted = next;
      if (!waits) run().catch((error: unknown) => logSwallow("canvas", error, "the code stays uncoloured"));
    },
    close() {
      ended = true;
    },
  };
}

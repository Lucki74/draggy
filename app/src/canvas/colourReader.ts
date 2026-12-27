import type { Segment } from "../diff/highlightLines";
import { logSwallow } from "../logger";
import { blockStarts, type CodeBlock } from "./codeBlocks";

export interface ColourRequest {
  language: string;
  /** Null when it is the text of the request before, whose lines the worker still has. */
  text: string | null;
  parts: { id: number; from: number; to: number }[];
}

export type ColourReply = [id: number, colours: Segment[][]][];

interface Wanted {
  text: string;
  blocks: CodeBlock[];
  inView: ReadonlySet<number>;
}

export interface ColourReader {
  /** Asks for the colours of the blocks in view. A newer text takes the place of one that still waits. */
  read: (wanted: Wanted) => void;
  close: () => void;
}

/** Has the worker read one text at a time. It starts with the first text; where it can't, the code stays uncoloured. */
export function createColourReader(
  language: string,
  onColours: (read: CodeBlock[], colours: Map<number, Segment[][]>) => void,
): ColourReader {
  let worker: Worker | null = null;
  let ended = false;
  let running: Wanted | null = null;
  let waiting: Wanted | null = null;
  let sentText: string | null = null;
  /** The blocks of `sentText` that were asked for already. */
  let asked = new Set<number>();

  const close = () => {
    ended = true;
    worker?.terminate();
    worker = null;
  };
  const fail = (error: unknown) => {
    if (!ended) logSwallow("canvas", error, "the code stays as it is coloured now");
    close();
  };

  const start = () => {
    const started = new Worker(new URL("./colourWorker.ts", import.meta.url), { type: "module" });
    started.onerror = (event) => fail(event.message);
    started.onmessage = ({ data }: MessageEvent<ColourReply>) => {
      const done = running;
      running = null;
      if (done) onColours(done.blocks, new Map(data));
      next();
    };
    return started;
  };

  const next = () => {
    if (ended || running || !waiting) return;
    const wanted = waiting;
    waiting = null;
    const isNew = wanted.text !== sentText;
    if (isNew) asked = new Set();
    const starts = blockStarts(wanted.blocks);
    const parts = wanted.blocks.flatMap(({ id, lineCount }, index) =>
      wanted.inView.has(id) && !asked.has(id) ? [{ id, from: starts[index], to: starts[index] + lineCount }] : [],
    );
    if (parts.length === 0) return;
    for (const { id } of parts) asked.add(id);
    sentText = wanted.text;
    try {
      worker ??= start();
      const request: ColourRequest = { language, text: isNew ? wanted.text : null, parts };
      worker.postMessage(request);
      running = wanted;
    } catch (error) {
      fail(error);
    }
  };

  return {
    read(wanted) {
      waiting = wanted;
      // Several blocks come into view at once, and one request can carry them all.
      queueMicrotask(next);
    },
    close,
  };
}

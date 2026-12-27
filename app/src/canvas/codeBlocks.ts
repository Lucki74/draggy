import type { Segment } from "../diff/highlightLines";

/** The text of the code editor in blocks of lines, so that a letter only touches the block it is typed in. */
export interface CodeBlock {
  id: number;
  text: string;
  lineCount: number;
  /** The coloured runs of each line, which always spell `text`. Null until they were read. */
  colours: Segment[][] | null;
}

const BLOCK_LINES = 50;
const NO_CLASSES: string[] = [];

/** A longer line stays plain. Its thousands of coloured runs are laid out again for every letter, which takes seconds. */
export const LONGEST_COLOURED_LINE = 10_000;

export function hasOverlongLine(text: string): boolean {
  let start = 0;
  while (text.length - start > LONGEST_COLOURED_LINE) {
    const end = text.indexOf("\n", start);
    if (end < 0 || end - start > LONGEST_COLOURED_LINE) return true;
    start = end + 1;
  }
  return false;
}

let lastId = 0;

const isHalfPair = (code: number) => code >= 0xd800 && code <= 0xdfff;

function plainLines(text: string): Segment[][] {
  return text.split("\n").map((line) => (line ? [{ text: line, classes: NO_CLASSES }] : []));
}

function cut(text: string, colours: Segment[][] | null): CodeBlock[] {
  const lines = text.split("\n");
  const blocks: CodeBlock[] = [];
  for (let start = 0; start < lines.length; start += BLOCK_LINES) {
    const part = lines.slice(start, start + BLOCK_LINES);
    blocks.push({
      id: ++lastId,
      text: part.join("\n"),
      lineCount: part.length,
      colours: colours && colours.slice(start, start + BLOCK_LINES),
    });
  }
  return blocks;
}

export const splitBlocks = (text: string): CodeBlock[] => cut(text, null);

const sameLine = (one: Segment[], other: Segment[] | undefined) =>
  other !== undefined &&
  one.length === other.length &&
  one.every(({ text, classes }, index) => {
    const run = other[index];
    return text === run.text && classes.length === run.classes.length && classes.every((name, at) => name === run.classes[at]);
  });

/** Takes the lines that stayed as they were, from the top and from the bottom, so that they are not drawn again. */
function reuseLines(old: Segment[][], next: Segment[][]): Segment[][] {
  let top = 0;
  while (top < next.length && sameLine(next[top], old[top])) top++;
  if (top === next.length && top === old.length) return old;
  const shift = old.length - next.length;
  return next.map((line, row) => {
    if (row < top) return old[row];
    if (sameLine(line, old[row])) return old[row];
    return sameLine(line, old[row + shift]) ? old[row + shift] : line;
  });
}

/** The colours of a text after an edit: what stayed keeps its own, what is new takes that of the letter before it. */
export function moveColours(old: string, colours: Segment[][], next: string): Segment[][] {
  const shorter = Math.min(old.length, next.length);
  let head = 0;
  while (head < shorter && old.charCodeAt(head) === next.charCodeAt(head)) head++;
  let tail = 0;
  while (tail < shorter - head && old.charCodeAt(old.length - 1 - tail) === next.charCodeAt(next.length - 1 - tail)) tail++;
  // An emoji is two code units, and two emoji may share one of them.
  if (head > 0 && isHalfPair(old.charCodeAt(head - 1))) head--;
  if (tail > 0 && isHalfPair(old.charCodeAt(old.length - tail))) tail--;

  const moved: Segment[][] = [[]];
  const add = (text: string, classes: string[]) => {
    text.split("\n").forEach((part, index) => {
      if (index > 0) moved.push([]);
      if (part) moved[moved.length - 1].push({ text: part, classes });
    });
  };
  const keep = (from: number, to: number) => {
    let at = 0;
    colours.forEach((line, index) => {
      if (index > 0) {
        if (at >= from && at < to) moved.push([]);
        at++;
      }
      for (const { text, classes } of line) {
        const part = text.slice(Math.max(0, from - at), Math.max(0, to - at));
        if (part) moved[moved.length - 1].push({ text: part, classes });
        at += text.length;
      }
    });
  };
  keep(0, head);
  add(next.slice(head, next.length - tail), moved[moved.length - 1].at(-1)?.classes ?? NO_CLASSES);
  keep(old.length - tail, old.length);
  return reuseLines(colours, moved);
}

/** The blocks of an edited text. Those the edit did not touch stay the same objects. */
export function editBlocks(blocks: CodeBlock[], text: string): CodeBlock[] {
  let first = 0;
  let start = 0;
  while (first < blocks.length - 1) {
    const end = start + blocks[first].text.length;
    if (text[end] !== "\n" || !text.startsWith(blocks[first].text, start)) break;
    start = end + 1;
    first++;
  }
  let last = blocks.length;
  let end = text.length;
  while (last > first + 1) {
    const from = end - blocks[last - 1].text.length;
    if (from <= start || text[from - 1] !== "\n" || !text.startsWith(blocks[last - 1].text, from)) break;
    end = from - 1;
    last--;
  }

  const touched = blocks.slice(first, last);
  const next = text.slice(start, end);
  const old = touched.map((block) => block.text).join("\n");
  if (next === old) return blocks;
  const colours = touched.some((block) => block.colours)
    ? moveColours(old, touched.flatMap((block) => block.colours ?? plainLines(block.text)), next)
    : null;
  const lineCount = next.split("\n").length;
  // A block keeps its id only while it holds the same lines, or late colours of the old block would cover the new one.
  const edited =
    lineCount > 2 * BLOCK_LINES
      ? cut(next, colours)
      : [{ id: touched.length === 1 ? touched[0].id : ++lastId, text: next, lineCount, colours }];
  return [...blocks.slice(0, first), ...edited, ...blocks.slice(last)];
}

/** Gives blocks the colours read for them. `read` is the text as it was then; an edit since moves its colours along. */
export function colourBlocks(blocks: CodeBlock[], read: CodeBlock[], colours: Map<number, Segment[][]>): CodeBlock[] {
  const readText = new Map(read.map((block) => [block.id, block.text]));
  return blocks.map((block) => {
    const found = colours.get(block.id);
    const text = readText.get(block.id);
    if (!found || text === undefined) return block;
    const current = text === block.text ? found : moveColours(text, found, block.text);
    const kept = block.colours ? reuseLines(block.colours, current) : current;
    return kept === block.colours ? block : { ...block, colours: kept };
  });
}

/** The line each block starts at, counted from 0. */
export function blockStarts(blocks: CodeBlock[]): number[] {
  let line = 0;
  return blocks.map((block) => {
    const start = line;
    line += block.lineCount;
    return start;
  });
}

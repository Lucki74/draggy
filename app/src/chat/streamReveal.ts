import { unified } from "unified";
import remarkParse from "remark-parse";
import remarkGfm from "remark-gfm";
import type { Element, Root } from "hast";
import type { VFile } from "vfile";
import { visit } from "unist-util-visit";
import { rawPages } from "./rawHtml";
import { remarkDollarMath, remarkTexMath, remarkUnfinishedCode } from "./texMath";

/** How a streamed reply is shown: a word at a time, at a pace set by how much is waiting.
 * The timing lives here, apart from React, so it can be tested. */

/** How far behind the stream the reveal runs: enough to even out bursts, too little to feel slow. */
const TARGET_LAG_MS = 320;

/** Once the stream has ended, what is left is shown within this long. */
const FINISH_MS = 260;

const MIN_CHARS_PER_SECOND = 30;

/** The slowest the rest goes once the stream has ended, so the end never trails off. */
const MIN_FINISH_CHARS_PER_SECOND = 900;

/** The longest a run without spaces is revealed as one piece, as in CJK text or a long URL. */
export const MAX_WORD_CHARS = 24;

const isSpace = (code: number) =>
  code === 32 || code === 10 || code === 9 || code === 13 || code === 12 || code === 0xa0;

/** A line that is only a dash so far. Until a word follows, Markdown makes the line above it a heading. */
const LONE_DASH = /^[ \t>]*[-=]+[ \t]+$/;

/** Where the next word ends, trailing spaces included, or `from` itself when none is ready yet. A
 * word still arriving at the end of a live stream waits for the rest of it. */
export function nextWordEnd(text: string, from: number, streaming: boolean): number {
  let index = from;
  while (index < text.length && isSpace(text.charCodeAt(index))) index++;

  const start = index;
  while (index < text.length && !isSpace(text.charCodeAt(index)) && index - start < MAX_WORD_CHARS) {
    index++;
  }
  if (index >= text.length) return streaming && index > start ? from : text.length;
  if (!isSpace(text.charCodeAt(index))) return index;

  while (index < text.length && isSpace(text.charCodeAt(index))) index++;
  if (streaming && LONE_DASH.test(text.slice(text.lastIndexOf("\n", start) + 1, index))) {
    const next = nextWordEnd(text, index, streaming);
    return next > index ? next : from;
  }
  return index;
}

export interface RevealState {
  position: number;
  /** Characters earned but not yet spent on a whole word. */
  budget: number;
}

/** One frame of the reveal. The speed follows the backlog, so bursts spread out evenly and a stall
 * never leaves the reveal far behind. */
export function advanceReveal(
  text: string,
  state: RevealState,
  elapsedMs: number,
  streaming: boolean,
): RevealState {
  const waiting = text.length - state.position;
  if (waiting <= 0) return { position: Math.min(state.position, text.length), budget: 0 };

  const speed = streaming
    ? Math.max(MIN_CHARS_PER_SECOND, (waiting * 1000) / TARGET_LAG_MS)
    : Math.max(MIN_FINISH_CHARS_PER_SECOND, (waiting * 1000) / FINISH_MS);

  let budget = state.budget + (speed * Math.max(0, elapsedMs)) / 1000;
  let position = state.position;

  for (;;) {
    const end = nextWordEnd(text, position, streaming);
    if (end <= position || end - position > budget) break;
    budget -= end - position;
    position = end;
  }

  // With nothing ready the budget is dropped, or it would come out later as a burst.
  if (nextWordEnd(text, position, streaming) <= position) budget = 0;

  return { position, budget };
}

/** How much two versions of a stream agree on, for a reply rewritten rather than extended. */
export function sharedPrefix(a: string, b: string): number {
  const limit = Math.min(a.length, b.length);
  let index = 0;
  while (index < limit && a.charCodeAt(index) === b.charCodeAt(index)) index++;
  return index;
}

const FENCE_OPENING = /^(`{3,}(?=[^`\n]*\n)|~{3,})([^\n]*)\n/;

export interface OpenFence {
  /** The language as written after the fence, or nothing. */
  language: string;
  code: string;
}

const closesFence = (text: string, marker: string, from: number): boolean =>
  new RegExp(`^ {0,3}${marker}${marker[0]}*[ \\t]*$`, "m").test(text.slice(from));

/** The code in a block that is only a fence nobody has closed yet, or null for anything else. */
export function readOpenFence(block: string): OpenFence | null {
  const opening = FENCE_OPENING.exec(block);
  if (!opening || closesFence(block, opening[1], opening[0].length)) return null;
  return { language: opening[2].trim().split(/\s/)[0], code: block.slice(opening[0].length) };
}

export interface WholeFence extends OpenFence {
  isOpen: boolean;
}

/** The code in a block that is only a fence, closed or not, or null for anything else. */
export function readFenceBlock(block: string): WholeFence | null {
  const open = readOpenFence(block);
  if (open) return { ...open, isOpen: true };
  const opening = FENCE_OPENING.exec(block);
  if (!opening) return null;
  const code = block.slice(opening[0].length).trimEnd();
  return { language: opening[2].trim().split(/\s/)[0], code: code.slice(0, code.lastIndexOf("\n") + 1), isOpen: false };
}

const blockParser = unified().use(remarkParse).use(remarkGfm).use(remarkDollarMath).use(remarkTexMath);
const unfinishedParser = blockParser().use(remarkUnfinishedCode);

/** Where the code in a Markdown text is, so a rewrite of the text can leave it alone. */
export function codeRanges(source: string, unfinished: boolean): { start: number; end: number }[] {
  if (!/[`~\t]| {4}/.test(source)) return [];
  const ranges: { start: number; end: number }[] = [];
  visit((unfinished ? unfinishedParser : blockParser).parse(source), (node) => {
    const { position } = node;
    const isCode = node.type === "code" || node.type === "inlineCode" || (node.type === "text" && node.data?.unfinishedCode);
    if (isCode && position) ranges.push({ start: position.start.offset ?? 0, end: position.end.offset ?? source.length });
  });
  return ranges;
}

/** Where each top-level block starts. A finished block never changes, so only the last is rendered
 * again as the stream grows. */
export function blockStarts(source: string, previous?: { source: string; starts: number[] }): number[] {
  // Only the last two blocks can still change shape, so a stream that grew is parsed from there.
  let base = 0;
  let kept: number[] = [];
  const grew = previous && source.startsWith(previous.source);
  // Everything after an open fence is code until the fence closes, so there is nothing to parse.
  if (grew && readOpenFence(source.slice(previous.starts[previous.starts.length - 1]))) return previous.starts;
  if (grew && previous.starts.length > 2) {
    base = previous.starts[previous.starts.length - 2];
    kept = previous.starts.slice(0, -2);
  }

  const rest = source.slice(base);
  const { children } = blockParser.parse(rest);
  // A page written as HTML is one block, blank lines and all.
  const inside = new Set<unknown>(rawPages(children, rest, true).flatMap(([first, last]) => children.slice(first + 1, last + 1)));
  const found = children.filter((child) => !inside.has(child)).map((child) => base + (child.position?.start.offset ?? 0));

  const starts = [...kept, ...found];
  if (starts.length === 0 || starts[0] !== 0) starts.unshift(0);
  return starts;
}

/** The caret stays out of these: code keeps its layout and maths its own markup. Void elements
 * are here too, since React throws (error 137) on a <br> or <img> given a child. */
const UNWRAPPED_TAGS = new Set([
  "pre", "code", "svg", "math", "script", "style", "draggy-cite",
  "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr",
]);

const classesOf = (element: Element): string[] => {
  const value = element.properties?.className;
  return Array.isArray(value) ? value.map(String) : typeof value === "string" ? value.split(" ") : [];
};

/** Puts the ember caret after the last word written, inside the innermost block holding it, so it
 * sits on the line being written rather than under it. Code and maths are left alone. */
export function rehypeCaret() {
  return (tree: Root) => {
    let node: Root | Element = tree;
    for (;;) {
      const last: (typeof node.children)[number] | undefined = [...node.children]
        .reverse()
        .find((child) => !(child.type === "text" && !child.value.trim()));
      if (
        last?.type !== "element" ||
        UNWRAPPED_TAGS.has(last.tagName) ||
        classesOf(last).some((name) => name.startsWith("katex"))
      ) {
        break;
      }
      node = last;
    }
    node.children.push({
      type: "element",
      tagName: "span",
      properties: { className: ["ember-caret"], ariaHidden: "true" },
      children: [],
    });
  };
}

/** The last line of a fence that is closed, in a list or a quote as well. */
const FENCE_END = /\n[>\s]*(?:`{3,}|~{3,})\s*$/;

/** Marks each fence in a growing block that is closed already, whatever comes after it. */
export function rehypeClosedFences() {
  return (tree: Root, file: VFile) => {
    const source = String(file);
    visit(tree, "element", (element: Element) => {
      const code = element.tagName === "pre" ? element.children[0] : null;
      const [from, to] = [element.position?.start.offset, element.position?.end.offset];
      if (code?.type === "element" && from !== undefined && to !== undefined && FENCE_END.test(source.slice(from, to))) code.properties.dataClosed = "";
    });
  };
}

/** Wraps each word in a `stream-word`, which fades it in and knows where in the reply it stands.
 * `start` is where this block starts. Code and maths keep their own markup. */
export function rehypeWordFade({ start }: { start: number }) {
  let source = "";
  let read = 0;
  const wrap = (parent: Root | Element) => {
    const children: (typeof parent.children)[number][] = [];
    for (const child of parent.children) {
      if (child.type === "text") {
        // Text a plugin has split has no position of its own, so its words are looked up in the source.
        read = child.position?.start.offset ?? read;
        for (const piece of child.value.split(/(\s+)/)) {
          if (!piece) continue;
          const text = { type: "text" as const, value: piece };
          if (/^\s+$/.test(piece)) {
            children.push(text);
            read += piece.length;
            continue;
          }
          // A word with an escape in it looks different in the source. It is the next run of letters there.
          const found = source.indexOf(piece, read);
          const at = found < 0 ? read : found;
          children.push({ type: "element", tagName: "stream-word", properties: { at: start + at }, children: [text] });
          read = found < 0 ? at + source.slice(at).search(/\s|$/) : at + piece.length;
        }
        continue;
      }
      if (
        child.type === "element" &&
        !UNWRAPPED_TAGS.has(child.tagName) &&
        !classesOf(child).some((name) => name.startsWith("katex"))
      ) {
        wrap(child);
      }
      children.push(child);
    }
    parent.children = children;
  };
  return (tree: Root, file: { value: unknown }) => {
    source = String(file.value);
    read = 0;
    wrap(tree);
  };
}

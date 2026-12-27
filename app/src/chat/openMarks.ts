import type { Heading, Nodes, Paragraph, TableCell } from "mdast";
import remarkParse from "remark-parse";
import { unified } from "unified";
import { UNFINISHED_REMARK_PLUGINS } from "./markdown";

/** Draws the block being written as what it is about to be. The marks still open at its end are closed in
 * the copy that is drawn, so the elements are already the ones the finished text will have. */

const parser = unified().use(remarkParse).use(UNFINISHED_REMARK_PLUGINS);

/** Closes a link whose address is not there yet. The sanitizer drops the unknown scheme, and a link without
 * an address looks like plain text, so `[Your name]` never flashes up as a link. */
const LINK_END = "](unfinished:)";

/** An address, and perhaps a title, that has not reached its closing bracket. */
const OPEN_ADDRESS = /^\((?:\S*\s*|\S+\s+["'(][^\n]*)$/;

/** A picture that is not all there yet. Like the reply's own picture marks it is left out until it is. */
const OPEN_PICTURE = /^!\[[^\]\n]*(?:\](?:\((?:\S*\s*|\S+\s+["'(][^\n]*))?)?$/;

/** What emphasis starts with. A star before a dot or a slash, as in *.ts, is a pattern. */
const STARTS_WORD = /[\p{L}\p{N}\p{So}"'\u201C\u2018\u00AB\u00BF\u00A1([`*_~$\\<]/u;

/** The paragraph, heading or table cell the block ends in. */
function lastText(node: Nodes): Paragraph | Heading | TableCell | null {
  if (node.type === "paragraph" || node.type === "heading" || node.type === "tableCell") return node;
  const last = "children" in node ? node.children.at(-1) : undefined;
  return last ? lastText(last) : null;
}

/** Whether a run of marks after `before` and in front of `after` opens something. `2 * 3` and `a_b` do not. */
function opens(run: string, before: string, after: string): boolean {
  if (run[0] === "`") return /\S/.test(after) && !/\w/.test(before);
  if (!STARTS_WORD.test(after)) return false;
  if (run[0] === "~") return run.length === 2;
  return run.length <= 3 && !(run[0] === "_" ? /[\p{L}\p{N}]/u : /[A-Za-z0-9]/).test(before);
}

const cells = (row: string) => (row.trim().replace(/\|$/, "").match(/\\.|\|/g) ?? []).filter((bar) => bar === "|").length;

/** A table is only a table once its second line, the dashes, is there. Until then that line is filled in,
 * and a bar without a word after it is left out. */
function tableFromFirstLine(block: string, from: number): string {
  const lines = block.slice(from).trimEnd().split("\n").map((line) => /^([ \t>]*)(.*)$/.exec(line) ?? ["", "", ""]);
  const isRow = (index: number) => lines[index]?.[2].startsWith("|") ?? false;
  const last = lines.length - 1;
  const second = isRow(last - 1) && /^[|:\- \t]+$/.test(lines[last][2]);
  const first = second ? last - 1 : last;
  if (!isRow(first) || isRow(first - 1)) return block;

  const row = lines[first][2];
  if (!second && row === "|") return block.slice(0, block.lastIndexOf("|"));
  const count = cells(row);
  const written = second ? (lines[last][2].match(/:?-+:?/g) ?? []) : [];
  if (!/^\|(?:[ \t]+[^\s|]|[^|]+\|)/.test(row) || written.length > count) return block;

  // Inside a list or a quote the added line needs what the first one stands behind.
  const before = first > 0 ? lines[first][1] : block.slice(block.lastIndexOf("\n", from - 1) + 1, from);
  const kept = second ? block.slice(0, block.trimEnd().lastIndexOf("\n")) : block.trimEnd();
  return `${kept}\n${before.replace(/[^>\s]/g, " ")}|${Array.from({ length: count }, (_, index) => written[index] ?? "---").join("|")}|`;
}

export function closeOpenMarks(block: string): string {
  if (!/[*_~`[|]/.test(block)) return block;
  const text = lastText(parser.parse(block));
  const from = text?.position?.start.offset;
  const end = text?.position?.end.offset;
  // A blank line ends a paragraph, and with it every chance to close a mark in it.
  if (!text || from === undefined || end === undefined || /\n[ \t>]*\n/.test(block.slice(end))) return block;

  // What the parser has made into something is closed. Only its plain text can hold an open mark.
  const settled = new Map<number, { end: number; code: boolean }>();
  for (const child of text.children) {
    const code = child.type === "text" && Boolean(child.data?.unfinishedCode);
    if (child.position && (child.type !== "text" || code)) {
      settled.set(child.position.start.offset ?? 0, { end: child.position.end.offset ?? end, code });
    }
  }

  const open: string[] = [];
  let stop = end;
  let inCode = false;
  /** The block ends in plain text, not in code, a formula or anything finished. */
  let loose = false;
  for (let at = from; at < end; ) {
    const done = settled.get(at);
    if (done && !done.code) {
      at = done.end;
      loose = false;
      continue;
    }
    loose = !done;
    const char = block[at];
    const next = block[at + 1] ?? "";
    // From an open formula on, a star or a line belongs to the formula.
    if ((char === "$" && /[^\s\d]/.test(next)) || (char === "\\" && /[([]/.test(next))) {
      loose = false;
      break;
    }
    if (char === "\\") {
      at += 2;
      continue;
    }
    if (char === "!" && next === "[" && OPEN_PICTURE.test(block.slice(at, end))) {
      stop = at;
      break;
    }
    const before = at > from ? block[at - 1] : "";
    if (/[*_~`]/.test(char)) {
      let after = at + 1;
      while (after < end && block[after] === char && !settled.has(after)) after++;
      const run = block.slice(at, after);
      if (opens(run, before, after < end ? String.fromCodePoint(block.codePointAt(after)!) : "")) open.push(run);
      inCode = Boolean(done) && open.at(-1) === run;
      if (done) break;
      at = after;
      continue;
    }
    if (char === "[" && /[^\w!\]]|^$/.test(before) && STARTS_WORD.test(next) && !/\d/.test(next)) open.push(LINK_END);
    if (char === "]" && open.includes(LINK_END)) {
      if (OPEN_ADDRESS.test(block.slice(at + 1, end))) {
        stop = at;
        break;
      }
      open.splice(open.lastIndexOf(LINK_END), 1);
    }
    at++;
  }

  let head = block.slice(0, stop);
  let rest = stop < end ? "" : block.slice(end);
  if (loose && !rest) {
    // Half of a closing mark, or an opening one whose word has not come yet.
    const half = /[*_~]+$/.exec(head)?.[0] ?? "";
    if (open.length > 0 || half.length > 1) head = head.slice(0, head.length - half.length);
  }
  if (open.length > 0) {
    const kept = head.trimEnd();
    rest = head.slice(kept.length) + rest;
    // A lone backslash would escape the closing mark.
    head = (inCode ? kept : kept.replace(/([^\\](?:\\\\)*)\\$/, "$1")) + open.reverse().join("");
  }
  return text.type === "paragraph" ? tableFromFirstLine(head + rest, from) : head + rest;
}

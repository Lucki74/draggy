import type { Element, ElementContent, Root } from "hast";

/** Paper does not scroll, and a style sheet cannot measure words. So the letter size and the column widths of each
 * table are worked out as the page is written, as variables that only the print styles read. */

/** Between the margins of A4 in CSS pixels, as WebKitGTK prints it. The other engines have a little more. */
const PAGE = 630;
/** The times and dots to the left of the text. A table that needs the room is printed across them. */
export const RAIL = 90;
/** What a list, a quote or a bubble takes from the tables in it. */
const INDENT = 28;
/** In pixels, from the usual letters down to seven points, the smallest that read well on paper, each with the room
 * it leaves at both sides of a cell. */
const SIZES = [
  { letters: 13.8, padding: 6 },
  { letters: 12.6, padding: 6 },
  { letters: 11.4, padding: 5 },
  { letters: 10.2, padding: 4 },
  { letters: 9.4, padding: 3 },
];
/** In lines. Half a page, which is the most that a row may leave empty. */
const TALL_ROW = 24;
/** With this many, a table takes the whole width of the page before its lines get short. */
const MANY_COLUMNS = 5;

/** The widths of Geologica's bold letters from the space to "~", in hundredths of the letter size. */
const GEOLOGICA = (
  "24 34 44 65 65 104 77 24 36 36 57 65 29 40 29 47 69 46 60 59 61 59 65 57 62 64 31 31 65 65 65 51 " +
  "85 72 65 70 73 63 60 76 77 32 52 72 56 93 77 83 65 83 68 64 58 76 69 104 69 64 59 36 47 36 65 56 " +
  "50 58 66 53 66 59 41 61 65 29 29 59 29 98 65 62 66 66 44 52 45 63 55 82 59 57 51 36 32 36 65"
).split(" ").map((width) => Number(width) / 100);
/** Other letters come from a font of the system, so these are on the wide side. */
const OTHERS: [RegExp, number][] = [
  [/[\p{M}\p{Cf}]/u, 0],
  [/[—…ЖМФШЩЫЮжмфшщыю\p{Script=Hangul}]/u, 1],
  [/\p{Extended_Pictographic}/u, 1.4],
  [/\p{Lu}/u, 0.75],
];
const OTHER_LETTER = 0.64;
const CODE_LETTER = 0.52;
/** Code stands on a ground that is wider than its letters, on every line of it. */
const CODE_GROUND = 0.65;

/** Engines round the widths of letters, each in its own way. A line that has the room gets this much more. */
const withSpare = (width: number) => width * 1.05 + 0.25;

/** Scripts that break between any two letters. */
const UNSPACED = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Thai}\p{Script=Lao}\p{Script=Khmer}]/u;

/** "Apache-2.0" and "and/or" may break after the sign, a date may not. */
const WORD_BREAKS = /(?<=[\p{L}\d]{2}-)(?=\p{L}{2})|(?<=\p{L}{2}-)(?=\d[\p{L}\d.])|(?<=\p{L}{2}\/)(?=\p{L}{2})/u;
/** A path, an address or a long name in code breaks after its signs and before its capitals. */
const CODE_BREAKS = /(?<=[/\\_.:=?&#%@+-])(?=[\p{L}\d])|(?<=[\p{Ll}\d])(?=\p{Lu})/u;
const LONG_CODE = 16;

interface Column {
  /** The longest piece that has to stay whole, in letter sizes. */
  least: number;
  /** The longest cell on a single line. */
  whole: number;
}

// Without its accent, as that takes no room of its own.
const letterWidth = (letter: string) =>
  GEOLOGICA[letter.normalize("NFD").charCodeAt(0) - 32] ?? OTHERS.find(([letters]) => letters.test(letter))?.[1] ?? OTHER_LETTER;

const widthOf = (text: string, isCode: boolean) =>
  [...text].reduce((sum, letter) => sum + (UNSPACED.test(letter) ? 1 : isCode ? CODE_LETTER : letterWidth(letter)), 0);

/** Measures a cell, and marks where its long names may break. */
function measure(cell: Element): Column {
  const column = { least: 0, whole: 0 };
  let piece = 0;
  const grow = (width: number) => {
    piece += width;
    column.whole += width;
    column.least = Math.max(column.least, piece);
  };
  const read = (element: Element, isCode: boolean, isAddress: boolean) => {
    const lineStart = isCode ? CODE_GROUND : 0;
    element.children = element.children.flatMap((child): ElementContent[] => {
      if (child.type === "element") {
        const startsCode = child.tagName === "code";
        if (startsCode) grow(CODE_GROUND);
        read(child, isCode || startsCode, isAddress || [child.properties.className].flat().includes("long-word"));
      }
      if (child.type !== "text") return [child];
      const parts: ElementContent[] = [];
      for (const word of child.value.split(/(\s+)/)) {
        if (!word.trim()) {
          column.whole += widthOf(word, isCode);
          if (word) piece = lineStart;
          parts.push({ type: "text", value: word });
          continue;
        }
        const breaks = isAddress || (isCode && word.length >= LONG_CODE) ? CODE_BREAKS : WORD_BREAKS;
        word.split(breaks).forEach((part, position) => {
          if (position > 0) {
            piece = lineStart;
            parts.push({ type: "element", tagName: "wbr", properties: {}, children: [] });
          }
          if (UNSPACED.test(part)) {
            column.whole += widthOf(part, isCode);
            column.least = Math.max(column.least, 1);
          } else grow(widthOf(part, isCode));
          parts.push({ type: "text", value: part });
        });
      }
      return parts;
    });
  };
  read(cell, false, false);
  return column;
}

const sumOf = (widths: number[]) => widths.reduce((sum, width) => sum + width, 0);

/** Widths that fill `room` and make the rows as low as they can be: each column gets its share of the text, and half
 * of its longest word for what stays empty at the end of a line. */
function shareOut(room: number, least: number[], whole: number[]): number[] {
  const widths = (share: number) => whole.map((width, position) => Math.max(least[position], Math.min(width, width * share + least[position] / 2)));
  let [low, high] = [0, 1];
  for (let step = 0; step < 30; step++) {
    const middle = (low + high) / 2;
    if (sumOf(widths(middle)) > room) high = middle;
    else low = middle;
  }
  return widths(low);
}

/** Widths for a table that has to break words: in as few columns as will do, those with the longest, and there most
 * words only once. */
function squeeze(room: number, least: number[]): number[] {
  const widest = least.map((_, position) => position).sort((a, b) => least[b] - least[a]);
  for (let count = 1; ; count++) {
    const broken = new Set(widest.slice(0, count));
    const wanted = sumOf(widest.slice(0, count).map((position) => least[position]));
    const part = (room - (sumOf(least) - wanted)) / wanted;
    if (part >= 0.55 || count === least.length) return least.map((width, position) => (broken.has(position) ? width * part : width));
  }
}

export interface TableLayout {
  letters: number;
  padding: number;
  isWide: boolean;
  /** In pixels. Together they fill the room, unless every line fits in less. */
  widths: number[];
  isFull: boolean;
}

/** The largest letters at which every word stays whole in `room`, or across the rail, in `reach`. */
export function layOut(columns: Column[], room: number, reach: number): TableLayout {
  const widthsAt = ({ letters, padding }: (typeof SIZES)[number], width: keyof Column) =>
    columns.map((column) => column[width] * letters + 2 * padding + 2);
  const needs = (size: (typeof SIZES)[number], width: keyof Column) => sumOf(widthsAt(size, width));
  const isWide = reach > room && needs(SIZES[0], columns.length < MANY_COLUMNS ? "least" : "whole") > room;
  const space = isWide ? reach : room;
  const fitting = SIZES.find((size) => needs(size, "least") <= space);
  const size = fitting ?? SIZES[SIZES.length - 1];
  const least = widthsAt(size, "least");
  const widths = fitting ? shareOut(space, least, widthsAt(size, "whole")) : squeeze(space, least);
  return { ...size, isWide, widths, isFull: needs(size, "whole") > space };
}

function prepare(table: Element, room: number, reach: number): void {
  const columns: Column[] = [];
  const visit = (parent: Element) => {
    let position = 0;
    for (const child of parent.children) {
      if (child.type !== "element") continue;
      if (child.tagName !== "th" && child.tagName !== "td") visit(child);
      else {
        const { least, whole } = measure(child);
        const column = (columns[position++] ??= { least: 0, whole: 0 });
        column.least = Math.max(column.least, least);
        column.whole = Math.max(column.whole, withSpare(whole));
      }
    }
  };
  visit(table);
  const { letters, padding, isWide, widths, isFull } = layOut(columns, room, reach);
  const total = sumOf(widths);
  const shares = widths.map((width) => ((width / total) * 100).toFixed(2));
  table.properties.style = `--letters:${letters}px;--padding:${padding}px;--width:${isFull ? PAGE * 2 : Math.ceil(total)}px;--columns:${shares.map((share) => `${share}fr`).join(" ")}`;
  const isTall = columns.some(({ whole }, position) => (whole * letters) / (widths[position] - 2 * padding) > TALL_ROW);
  const kinds = [isWide && "wide", isTall && "tall"].filter((kind) => kind !== false);
  if (kinds.length > 0) table.properties.className = kinds;
  const children = shares.map((share): Element => ({
    type: "element",
    tagName: "col",
    properties: { style: `--share:${share}%` },
    children: [],
  }));
  table.children.unshift({ type: "element", tagName: "colgroup", properties: {}, children });
}

/** Gets the tables of a text ready for paper. Those in a bubble stay within it. */
export function rehypePaperTables({ isInBubble }: { isInBubble: boolean }) {
  const visit = (parent: Root | Element, room: number, reach: number) => {
    for (const child of parent.children) {
      if (child.type !== "element") continue;
      if (child.tagName === "table") prepare(child, room, reach);
      else if (["ul", "ol", "blockquote"].includes(child.tagName)) visit(child, room - INDENT, room - INDENT);
      else visit(child, room, room);
    }
  };
  const room = PAGE - RAIL - (isInBubble ? INDENT : 0);
  return (tree: Root) => visit(tree, room, isInBubble ? room : PAGE);
}

import { TOOL_MARKER_RE } from "../toolParsing";

// Finds a model stuck repeating itself, so the reply can be stopped.
export interface RepetitionResult {
  hasLoop: boolean;
  pattern?: string;
  repeatCount?: number;
  trimmedText: string;
}

const REDACTED_MARKER = /==\s*\[REDACTED\]\s*==/gi;

/** Copies in a row before anything counts as a loop. A page may well hold nine equal rows of a sudoku. */
const LOOP_COPIES = 12;
/** Characters the copies hold together. The equal squares of a game board or the rows of an empty map stay below. */
const LOOP_CHARS = 4000;
/** The same inside code. The 81 fields of a sudoku take over 8,000 when their quotes are escaped in a call. */
const CODE_LOOP_CHARS = 10_000;
/** Nobody writes one sentence twelve times in a row, so plain words outside code are stopped much sooner. */
const PROSE_LOOP_CHARS = 400;
/** Different words, since a list or a row of a table repeats one or two of them. */
const PROSE_WORDS = 3;

/** The longest part that is seen to repeat: a sentence, a paragraph or a block of lines. */
const MAX_UNIT = 1000;

// A bracket, an equals sign or a semicolon marks code, and a bar marks a table.
const PROSE = /^[\p{Alphabetic}\p{N}\s.,!?:'"\u2018\u2019\u201C\u201D\u2026\u2013\u2014*#\u3000-\u303F\uFF00-\uFF0F\uFF1A\uFF1F-]+$/u;
/** Chinese and Japanese put no spaces between words, so each character counts as one. */
const WORD = /[\u3040-\u30FF\u3400-\u9FFF]|[^\P{Alphabetic}\u3040-\u30FF\u3400-\u9FFF]+/gu;

const isSpace = (character: string) => character.trim() === "";

function endWithoutSpace(text: string, end: number): number {
  while (end > 0 && isSpace(text[end - 1])) end--;
  return end;
}

/** How often `text.slice(start, end)` stands at the end of the text in a row, space between the copies aside. */
function countCopies(text: string, start: number, end: number): { copies: number; first: number } {
  const unit = text.slice(start, end);
  let copies = 1;
  let first = start;
  for (;;) {
    const before = endWithoutSpace(text, first);
    if (before < unit.length || !text.startsWith(unit, before - unit.length)) return { copies, first };
    first = before - unit.length;
    copies++;
  }
}

function isProse(unit: string): boolean {
  return PROSE.test(unit) && new Set(unit.match(WORD)).size >= PROSE_WORDS;
}

/** Whether the text ends inside a code block or a tool call, where a line may well repeat and a wrong stop loses a file. */
function endsInCode(text: string): boolean {
  if (TOOL_MARKER_RE.test(text)) return true;
  const fences = text.split("\n").filter((line) => line.trimStart().startsWith("```"));
  return fences.length % 2 === 1;
}

/** Looks for a loop at the end of a reply and returns the text with one copy left. It runs on every token, so
 * `added`, the part that is new since the last call, lets it skip what the earlier calls already ruled out. */
export function detectRepetition(text: string, added = text): RepetitionResult {
  // Refusal or redaction loops where a model repeatedly emits safety placeholders.
  const redactedMatches = added.includes("=") ? [...text.matchAll(REDACTED_MARKER)] : [];
  if (redactedMatches.length >= 2) {
    const firstIdx = redactedMatches[0].index ?? 0;
    const trimmed = text.slice(0, firstIdx).trimEnd();
    return {
      hasLoop: true,
      pattern: "== [REDACTED] ==",
      repeatCount: redactedMatches.length,
      trimmedText: trimmed || text.slice(0, redactedMatches[1].index ?? 0).trimEnd(),
    };
  }

  const end = endWithoutSpace(text, text.length);
  const last = text[end - 1];
  for (let start = end - 1; start >= Math.max(0, end - MAX_UNIT); start--) {
    // An earlier copy would end right before this one, in the same character. Most starts go no further.
    if (isSpace(text[start]) || text[endWithoutSpace(text, start) - 1] !== last) continue;
    const { copies, first } = countCopies(text, start, end);
    const unit = text.slice(start, end);
    // Up to half of what repeats, a longer part is only several copies of this one.
    if (copies > 1) start = Math.min(start, end - Math.floor((end - first) / 2));
    if (copies < LOOP_COPIES || end - first < PROSE_LOOP_CHARS) continue;
    if (end - first < LOOP_CHARS && !isProse(unit)) continue;
    // Reads the whole text, so it comes last.
    if (end - first >= CODE_LOOP_CHARS || !endsInCode(text)) {
      return { hasLoop: true, pattern: unit, repeatCount: copies, trimmedText: text.slice(0, first + unit.length) };
    }
  }
  return { hasLoop: false, trimmedText: text };
}

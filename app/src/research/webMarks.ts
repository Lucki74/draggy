import { ABBREVIATION, findPassage, preparePage, type PreparedPage, type ReadPage } from "./passages";

/** Turns the marks a model writes after a statement, such as [s1], into marks the app has checked against the pages read in
 * this turn. `core/crates/research/src/web_marks.rs` is the same code; `shared/fixtures/research/webMarks.json` holds both to it. */

/** A page this reply read, kept on its step for the marks and the line of sources under the answer. */
export interface CitedPage {
  id: string;
  title: string;
  /** The address that answered. The site is named by it, never by what the page calls itself. */
  url: string;
  /** What each mark on this page stands on: mark s2.1 on `passages[0]`. Empty when no statement could be checked. */
  passages: string[][];
}

/** What the reply shows, and for each page the passages behind its marks: `[s2.1]` shows `cited.s2[0]`. */
export interface SettledMarks {
  text: string;
  cited: Record<string, string[][]>;
}

/** One mark or several side by side, "[s1, s2]" or "[s1][s2]", but not a Markdown link. */
const MARK = /[ \t]*(\[s\d+(?:\.\d+)?(?:[ \t]*[,;][ \t]*s\d+(?:\.\d+)?)*\](?:[ \t]*\[s\d+(?:\.\d+)?(?:[ \t]*[,;][ \t]*s\d+(?:\.\d+)?)*\])*)(?!\()/g;
/** A mark as `settle` writes it. */
const CHECKED_MARK = / ?\[(s\d+\.\d+(?:,s\d+\.\d+)*)\]/g;
/** A mark still being written, at the end of the text, or the space before one. */
const OPEN_MARK = /[ \t]*(?:\[(?:s[\d.,; \ts]*)?)?$/;
/** The same in a reply that was stopped or reached its limit there. */
const CUT_MARK = /[ \t]*\[s\d[\d.,; \ts]*$/;
/** Not before a small letter: "Crumb Inc. was founded" goes on. */
const SENTENCE_END = new RegExp(String.raw`[.!?…]+(?<!${ABBREVIATION})["”’»)*_]*(?=\s|$)(?!\s+\p{Ll})`, "gu");
/** A following sentence longer than this is not waited for, so a stream never stands still for long. */
const MAX_WAIT_CHARS = 200;

interface Mark {
  /** Where it stands in the output, which holds no marks yet. */
  at: number;
  sources: { id: string; passages: string[] }[];
}

/** Where code is, fenced or in backticks: a bracket in there is code. An open one runs to the end. */
function codeSpans(text: string): { start: number; end: number }[] {
  const spans: { start: number; end: number }[] = [];
  const opening = /(?:^|\n)[ \t]*(`{3,}|~{3,})|(`+)/g;
  for (let match = opening.exec(text); match; match = opening.exec(text)) {
    const fence = match[1] ?? match[2];
    const start = match.index + match[0].length - fence.length;
    const closing = match[1] ? new RegExp(`\\n[ \\t]*${fence[0]}{${fence.length},}[ \\t]*(?=\\n|$)`, "g") : new RegExp(`(?<!\`)${fence}(?!\`)`, "g");
    closing.lastIndex = opening.lastIndex;
    const end = closing.exec(text) ? closing.lastIndex : match[1] ? text.length : opening.lastIndex;
    spans.push({ start, end });
    opening.lastIndex = Math.max(end, opening.lastIndex);
  }
  return spans;
}

const lineStart = (text: string, at: number) => text.lastIndexOf("\n", at - 1) + 1;

/** Where the sentence that ends at `at` starts, in the paragraph, list item or table row that starts at `block`. */
function sentenceStart(text: string, block: number, at: number): number {
  const line = text.slice(block, at).trimEnd();
  let start = 0;
  for (const end of line.matchAll(SENTENCE_END)) {
    const after = end.index + end[0].length;
    if (after < line.length) start = after;
  }
  return block + start;
}

export class WebMarks {
  private pages = new Map<string, PreparedPage>();
  private ids = new Map<string, string>();
  private found = new Map<string, string | null>();
  /** The passages of the marks in the text that is finished, which later passes number on from. */
  private kept: Record<string, string[][]> = {};
  private readonly earlier: number;

  /** `earlier` is how many pages the chat's earlier replies read: ids go on from there, so an old mark never names a new page. */
  constructor(earlier: number) {
    this.earlier = earlier;
  }

  /** Keeps a page read in this turn and gives its id. A further part of the same page keeps the id. */
  add(page: ReadPage): string {
    const id = this.ids.get(page.url) ?? `s${this.earlier + this.pages.size + 1}`;
    this.ids.set(page.url, id);
    const held = this.pages.get(id);
    const prepared = preparePage(page);
    this.pages.set(id, held ? { about: held.about, sentences: [...held.sentences, ...prepared.sentences] } : prepared);
    this.found.clear();
    return id;
  }

  private passageFor(statement: string, id: string): string | null {
    const page = this.pages.get(id);
    if (!page) return null;
    const key = `${id}\n${statement}`;
    let passage = this.found.get(key);
    if (passage === undefined) this.found.set(key, (passage = findPassage(statement, page)));
    return passage;
  }

  /** The text with only checked marks. While `streaming`, what could still change is held back from the end.
   * Finished text is remembered, so call it once for each piece the model wrote. */
  settle(raw: string, streaming: boolean): SettledMarks {
    if (this.pages.size + this.earlier === 0) return { text: raw, cited: this.kept };
    const code = codeSpans(raw);
    const inCode = (at: number) => code.some((span) => at >= span.start && at < span.end);

    let source = raw;
    const open = (streaming ? OPEN_MARK : CUT_MARK).exec(raw);
    if (open && !inCode(open.index)) source = raw.slice(0, open.index);

    let text = "";
    let from = 0;
    let lastMark = 0;
    const marks: Mark[] = [];
    for (const match of source.matchAll(MARK)) {
      const bracket = match.index + match[0].indexOf("[");
      const end = match.index + match[0].length;
      // "[s1]: https://…" on a line of its own is the address of a Markdown link.
      const isAddress = source[end] === ":" && !source.slice(lineStart(source, bracket), bracket).trim();
      if (isAddress || inCode(bracket)) continue;
      text += source.slice(from, match.index);
      from = end;
      // "free [s1]." reads as "free." and then the mark.
      const stop = /^[.!?…]+/.exec(source.slice(from));
      if (stop) {
        text += stop[0];
        from += stop[0].length;
      }
      const block = lineStart(text, text.length);
      const start = sentenceStart(text, block, text.length);
      // Each half of "A [s1] and B [s2]" may stand on a page of its own.
      const statements = [text.slice(start), ...(lastMark > start && lastMark < text.length ? [text.slice(lastMark)] : [])];
      lastMark = text.length;
      const ids = [...new Set(match[1].match(/s\d+/g))];
      const sources = ids.flatMap((id) => {
        const passage = statements.map((statement) => this.passageFor(statement, id)).find((found) => found !== null);
        return passage ? [{ id, passages: [passage] }] : [];
      });
      if (sources.length > 0) marks.push({ at: text.length, sources });
    }
    text += source.slice(from);
    const settled = this.write(text, this.joined(text, marks, streaming), streaming);
    if (!streaming) this.kept = settled.cited;
    return settled;
  }

  /** Two sentences in a row from the same page need one mark, at the end of the second. */
  private joined(text: string, marks: Mark[], streaming: boolean): { marks: Mark[]; end: number } {
    const kept: Mark[] = [];
    let end = text.length;
    const written = text.trimEnd().length;
    for (const [index, mark] of marks.entries()) {
      const next = marks[index + 1];
      if (next?.at === mark.at) {
        next.sources = [...mark.sources, ...next.sources.filter(({ id }) => !mark.sources.some((source) => source.id === id))];
        continue;
      }
      const newline = text.indexOf("\n", mark.at);
      const line = text.slice(mark.at, newline === -1 ? undefined : newline);
      const sentence = [...line.matchAll(SENTENCE_END)].map((match) => match.index + match[0].length)[0];
      const nextEnd = mark.at + (sentence ?? line.length);
      const samePages = next && next.sources.map(({ id }) => id).join() === mark.sources.map(({ id }) => id).join();
      if (samePages && next.at === nextEnd && nextEnd - mark.at <= MAX_WAIT_CHARS) {
        next.sources = next.sources.map((source, at) => ({ ...source, passages: [...new Set([...mark.sources[at].passages, ...source.passages])] }));
        continue;
      }
      // The next sentence may still turn out to carry the mark for both.
      if (streaming && !next && nextEnd >= written && line.length <= MAX_WAIT_CHARS) end = mark.at;
      kept.push(mark);
    }
    return { marks: kept, end };
  }

  private write(text: string, settled: { marks: Mark[]; end: number }, streaming: boolean): SettledMarks {
    const cited = Object.fromEntries(Object.entries(this.kept).map(([id, passages]) => [id, [...passages]]));
    let out = "";
    let from = 0;
    for (const mark of settled.marks) {
      // Held back with the sentence it might move behind.
      if (streaming && mark.at === settled.end) {
        out += text.slice(from, mark.at);
        return { text: out, cited };
      }
      const refs = mark.sources.map(({ id, passages }) => `${id}.${(cited[id] ??= []).push(passages)}`);
      out += `${text.slice(from, mark.at)} [${refs.join(",")}]`;
      from = mark.at;
    }
    return { text: out + text.slice(from, settled.end), cited };
  }
}

/** The highest page id the chat's replies hold, for `new WebMarks`. */
export function pagesRead(replies: { steps?: { cited?: CitedPage }[] }[]): number {
  return Math.max(0, ...replies.flatMap(({ steps }) => (steps ?? []).map((step) => Number(step.cited?.id.slice(1) ?? 0))));
}

/** The text with each checked mark, and the space before it, replaced by what `write` gives for its pages. */
export function replaceMarks(text: string, write: (ids: string[]) => string): string {
  const code = codeSpans(text);
  return text.replace(CHECKED_MARK, (mark, refs: string, at: number) =>
    code.some((span) => at >= span.start && at < span.end) ? mark : write(refs.split(",").map((ref) => ref.split(".")[0])),
  );
}

/** A reply as plain text, for a search result or a voice. */
export function withoutMarks(text: string, steps: { cited?: CitedPage }[] = []): string {
  return steps.some((step) => step.cited) ? replaceMarks(text, () => "") : text;
}

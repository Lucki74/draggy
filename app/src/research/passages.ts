/** Finds where a page says what a statement says. `core/crates/research/src/passages.rs` is the same code, and
 * `shared/fixtures/research/webMarks.json` holds both to it. It compares words, so it can't see a fact turned round. */

export interface ReadPage {
  url: string;
  title: string;
  site?: string;
  published?: string;
  text: string;
}

type TokenKind = "word" | "name" | "number";
interface Token {
  kind: TokenKind;
  key: string;
}
interface Sentence {
  text: string;
  keys: Set<string>;
  /** The words of the heading it stands under, which often holds the version or the year. */
  heading: Set<string>;
}

/** A page cut into sentences once, since a reply asks about it many times. */
export interface PreparedPage {
  sentences: Sentence[];
  /** The words of its title, address, site and date. */
  about: Set<string>;
}

/** The share of a statement's weight a passage must hold. Lower finds more, but also what the page doesn't say. */
const MIN_SHARE = 0.55;
/** The share the passage itself must hold, as a title can hold most words of a statement about the page. */
const MIN_OWN_SHARE = 0.3;
/** A fact is often spread over neighbouring sentences: "Tern T3. Flight time: 46 minutes." */
const MAX_SENTENCES = 3;
/** Taken off per further sentence, so the shortest passage that says it wins. */
const LENGTH_COST = 0.04;
/** Names and numbers say more about what a statement is about than ordinary words. */
const NAME_WEIGHT = 1.5;
const MIN_TOKENS = 2;
/** Long enough for retry and retries to differ, short enough for renamed and renames to meet. */
const STEM_CHARS = 5;
const MAX_PASSAGE_CHARS = 400;

/** English and French words too common to tell two sentences apart. */
const COMMON = new Set(
  ("a an and are as at be been but by can did do does for from had has have he her his how i if in into is it its more " +
    "most no not of on or our she so than that the their them then there these they this those to too was we were what " +
    "when where which while who will with would you your also just now one only about after before over under both each " +
    "such le la les un une des du de et en est sont au aux ce cette ces dans pour par sur avec que qui il elle ils elles " +
    "se sa son ses ne pas plus ou").split(" "),
);

/** A dot behind a title or an initial, as in "Prof. J. Brand", which doesn't end a sentence. */
export const ABBREVIATION = String.raw`(?<![\p{L}\p{Nd}])(?:Dr|Prof|Mr|Mrs|Ms|Sr|Sra|St|\p{Lu})\.`;
const SENTENCE_GAP = new RegExp(String.raw`(?<=[.!?])(?<!${ABBREVIATION})[ \t]+(?=[\p{Lu}\p{Nd}"“(])`, "u");

const TOKEN = /\p{Nd}{1,3}(?: \p{Nd}{3})+(?!\p{Nd})|\p{Nd}+(?:[.,:]\p{Nd}+)*|[\p{L}\p{M}]+/gu;

/** "58,400", "58 400" and "58.400" are one number; "1.8" and "1,8" are too. */
function numberKey(raw: string): string {
  const dotted = raw.replace(/[,: ]/g, ".");
  return /^[1-9]\d{0,2}(\.\d{3})+$/.test(dotted) ? dotted.replaceAll(".", "") : dotted;
}

function wordKey(word: string): string {
  const letters = [...word];
  if (letters.length > STEM_CHARS) return letters.slice(0, STEM_CHARS).join("");
  return letters.length > 3 && word.endsWith("s") ? word.slice(0, -1) : word;
}

function tokensOf(text: string): Token[] {
  const tokens: Token[] = [];
  let first = true;
  for (const [raw] of text.normalize("NFKC").matchAll(TOKEN)) {
    if (/^\p{Nd}/u.test(raw)) {
      tokens.push({ kind: "number", key: numberKey(raw) });
    } else {
      const lower = raw.toLowerCase();
      const capitals = [...raw].filter((letter) => /\p{Lu}/u.test(letter)).length;
      // The first word has a capital anyway, so only a second one makes it a name.
      const isName = /^\p{Lu}/u.test(raw) && (!first || capitals > 1);
      if (isName || (raw.length > 1 && !COMMON.has(lower))) tokens.push({ kind: isName ? "name" : "word", key: wordKey(lower) });
    }
    first = false;
  }
  return tokens;
}

const keysOf = (text: string) => new Set(tokensOf(text).map((token) => token.key));

/** A line of Markdown as it reads, without links, emphasis and list marks. */
function plainLine(line: string): string {
  return line
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/^[ \t]*(?:#{1,6}|[-*+>]|\d+[.)])[ \t]+/, "")
    .replace(/[*`]|(?<![\p{L}\p{Nd}])_|_(?![\p{L}\p{Nd}])/gu, "")
    .replace(/[ \t]*\|[ \t]*/g, " · ")
    .replace(/^[ ·:-]+|[ ·]+$/g, "");
}

export function preparePage(page: ReadPage): PreparedPage {
  const sentences: Sentence[] = [];
  let heading = new Set<string>();
  for (const line of page.text.split("\n")) {
    const plain = plainLine(line);
    if (!plain) continue;
    if (/^ {0,3}#{1,6}[ \t]/.test(line)) heading = keysOf(plain);
    for (const part of plain.split(SENTENCE_GAP)) {
      const text = part.trim();
      if (text) sentences.push({ text, keys: keysOf(text), heading });
    }
  }
  return { sentences, about: keysOf([page.title, page.site, page.url, page.published].filter(Boolean).join(" ")) };
}

/** The passage that says the statement, or null. Every name and number has to stand in the passage, its heading or the
 * page's title: a wrong number can't be told from one worked out from the page, so neither passes. */
export function findPassage(statement: string, page: PreparedPage): string | null {
  const wanted = new Map<string, TokenKind>();
  for (const { key, kind } of tokensOf(statement)) if (wanted.get(key) === undefined || kind !== "word") wanted.set(key, kind);
  if (wanted.size < MIN_TOKENS) return null;
  const weightOf = (kind: TokenKind) => (kind === "word" ? 1 : NAME_WEIGHT);
  const total = [...wanted.values()].reduce((sum, kind) => sum + weightOf(kind), 0);

  let best: { value: number; from: number; to: number } | null = null;
  for (let from = 0; from < page.sentences.length; from++) {
    for (let to = from + 1; to <= Math.min(from + MAX_SENTENCES, page.sentences.length); to++) {
      const passage = page.sentences.slice(from, to);
      // The next section may be about another version, so a passage never runs into it.
      if (passage[passage.length - 1].heading !== passage[0].heading) break;
      let found = 0;
      let own = 0;
      let isWhole = true;
      for (const [key, kind] of wanted) {
        const inPassage = passage.some((sentence) => sentence.keys.has(key));
        if (inPassage || page.about.has(key) || passage[0].heading.has(key)) found += weightOf(kind);
        else if (kind !== "word") isWhole = false;
        if (inPassage) own += weightOf(kind);
      }
      const share = found / total;
      const value = share - (to - from - 1) * LENGTH_COST;
      if (isWhole && share >= MIN_SHARE && own / total >= MIN_OWN_SHARE && (!best || value > best.value)) best = { value, from, to };
    }
  }
  if (!best) return null;
  const text = [...page.sentences.slice(best.from, best.to).map((sentence) => sentence.text).join(" ")];
  return text.length > MAX_PASSAGE_CHARS ? `${text.slice(0, MAX_PASSAGE_CHARS).join("").trimEnd()}…` : text.join("");
}

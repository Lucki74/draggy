import entries from "virtual:settings-rows";
import type { SettingEntry } from "../../scripts/settingsRows";
import { translate } from "../i18n";
import type { IconName } from "../ui/icons/Icon";
import { SETTINGS_GROUPS, type SettingsTab } from "./pages";
import { OLD_PLACES, SEARCH_WORDS, wordsFor } from "./searchWords";

/** Finds a setting from what someone types. Each word counts for where it matched (FIELDS) times how
 * well (`closeness`), and one that matched nothing counts as zero. */

/** The name counts most, then what people call it, where it is, what it says and what is inside. */
const FIELDS = { name: 10, englishName: 9, words: 8, englishWords: 7, place: 4, description: 3, contents: 2 } as const;
type FieldName = keyof typeof FIELDS;

/** Typing exactly what a setting is called beats any loose match. Its everyday names count the same as
 * its own, so "API key" finds where to add one before the API server's row of that name. */
const EXACT = 12;
/** A name with nothing in it but the words typed goes before a longer one. */
const FULL_NAME = 1.5;
/** Results this much weaker than the best one are noise. */
const NOISE = 0.5;
const MOST_RESULTS = 20;

/** Case and accents out of the way, so "Réglages" and "reglages" are one word. */
export const fold = (text: string) => text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase().replace(/œ/g, "oe");

/** Words that carry the sentence, not the setting. Left out while others remain. */
const FILLER = new Set(
  fold(`a an the my me i it its is are be to of in on off for from with and or not no all every how do does can what where when which that this want need
  use using set setting settings change make turn get stop let enable disable switch adjust option options about please
  le la les l un une des de du d mon ma mes je il elle ce ca est et ou ne pas n tout tous toute toutes pour avec dans sur en au aux a qui que quand
  comment changer modifier activer desactiver empecher regler mettre reglage reglages parametre parametres
  el los las una unos mi mis me yo se que no y o todo todos toda todas para por con como cuando donde cambiar modificar activar desactivar poner dejar deje
  ajustar ajuste ajustes
  как мой моя мое мои мне меня я он она в во на из с со и или не для что где когда все всё чтобы изменить поменять включить выключить отключить сделать
  настройка настройки настроить`).split(/\s+/),
);

export interface SettingResult {
  id: string;
  page: SettingsTab;
  icon: IconName;
  name: string;
  /** From the group down: "Chat", "Talk", "Voice". A page's own result stops at its group. */
  place: string[];
  /** The card's name, for when the setting itself is not on screen. */
  card?: string;
  isPage: boolean;
  /** Its everyday name when that is what matched, then what the page says about it. */
  note: string;
}

interface Phrase {
  text: string;
  words: string[];
}

interface Candidate {
  result: Omit<SettingResult, "note">;
  description: string;
  fields: Record<FieldName, Phrase[]>;
  order: number;
}

const WORD = /[\p{L}\p{N}]+/gu;

const wordsOf = (text: string) => fold(text).match(WORD) ?? [];

const phrase = (text: string): Phrase => ({ text, words: wordsOf(text) });

const phrases = (texts: string[]) => texts.filter(Boolean).map(phrase);

/** The name as read on the page, up to where the page fills something in ("Signed in as {login}"). */
export const settingName = (language: string, key: string) => translate(language, key).split("{")[0].trim();

const sentence = (language: string, key: string | undefined) => {
  const text = key ? translate(language, key) : "";
  return text.includes("{") ? "" : text;
};

function buildCandidate(entry: SettingEntry, order: number, language: string): Candidate | null {
  for (const group of SETTINGS_GROUPS) {
    const page = group.pages.find((one) => one.id === entry.page);
    if (!page) continue;
    const isPage = entry.kind === "page";
    const key = entry.label ?? page.label;
    const name = settingName(language, key);
    const card = entry.group && settingName(language, entry.group);
    const place = [translate(language, group.label), ...(isPage ? [] : [translate(language, page.label)]), ...(card ? [card] : [])];
    const said = (wanted: string) => phrases([...wordsFor(SEARCH_WORDS, key, wanted), ...(isPage ? wordsFor(OLD_PLACES, key, wanted) : [])]);
    const oldPlaces = isPage ? [] : [page.label, key].flatMap((one) => wordsFor(OLD_PLACES, one, language));
    const description = sentence(language, entry.description);
    return {
      result: { id: `${page.id}/${isPage ? "" : key}`, page: page.id, icon: page.icon, name, place, card, isPage },
      description,
      fields: {
        name: phrases([name]),
        englishName: language === "en" ? [] : phrases([settingName("en", key)]),
        words: said(language),
        englishWords: language === "en" ? [] : said("en"),
        place: phrases([...place, ...oldPlaces]),
        description: phrases([description]),
        contents: phrases(entry.contents.map((one) => sentence(language, one))),
      },
      order,
    };
  }
  return null;
}

const indexes = new Map<string, Candidate[]>();

function indexFor(language: string): Candidate[] {
  const known = indexes.get(language);
  if (known) return known;
  const built = entries.map((entry, order) => buildCandidate(entry, order, language)).filter((one) => one !== null);
  indexes.set(language, built);
  return built;
}

/** Whether two words are within `limit` edits; swapped neighbours count as one. */
function withinEdits(typed: string, word: string, limit: number): boolean {
  if (Math.abs(typed.length - word.length) > limit) return false;
  let before: number[] = [];
  let above = Array.from({ length: word.length + 1 }, (_, index) => index);
  for (let i = 1; i <= typed.length; i++) {
    const row = [i];
    for (let j = 1; j <= word.length; j++) {
      const swap = typed[i - 1] === word[j - 1] ? 0 : 1;
      row[j] = Math.min(above[j] + 1, row[j - 1] + 1, above[j - 1] + swap);
      if (i > 1 && j > 1 && typed[i - 1] === word[j - 2] && typed[i - 2] === word[j - 1]) row[j] = Math.min(row[j], before[j - 2] + 1);
    }
    before = above;
    above = row;
  }
  return above[word.length] <= limit;
}

/** How close a typed word is to one on the page: 1 is the same word, 0 is not it at all. */
export function closeness(typed: string, word: string): number {
  if (typed === word) return 1;
  // "all" is too little of "allow" to count as much as "micro" does of "microphone".
  if (word.startsWith(typed)) return typed.length >= 5 || typed.length * 2 > word.length + 1 ? 0.85 : 0.6;
  // "downloading" for "download", "темы" for "тема".
  if (word.length >= 4 && typed.startsWith(word) && typed.length - word.length <= 3) return 0.75;
  if (typed.length < 4) return 0;
  // A slip in the first letter is rare, and allowing it makes "code" match "mode".
  const limit = typed.length >= 8 ? 2 : 1;
  if (typed[0] === word[0] && word.length >= 4) {
    // One stem, two endings: "planifier" and "planification".
    let shared = 0;
    while (shared < typed.length && typed[shared] === word[shared]) shared++;
    if (shared >= 5 && shared * 2 >= word.length) return 0.65;
    if (withinEdits(typed, word, limit)) return 0.5;
    if (typed.length >= 5 && word.length > typed.length && withinEdits(typed, word.slice(0, typed.length), 1)) return 0.45;
  }
  return word.includes(typed) ? 0.45 : 0;
}

/** The best a typed word does in a phrase. Two words run together count too: "darkmode". */
function closenessIn(typed: string, { words }: Phrase): number {
  let best = 0;
  words.forEach((word, index) => {
    best = Math.max(best, closeness(typed, word));
    if (best < 0.8 && index > 0 && typed.length >= 5 && words[index - 1] + word === typed) best = 0.8;
  });
  return best;
}

function typedWords(query: string): string[] {
  const all = [...new Set(wordsOf(query))];
  const telling = all.filter((word) => !FILLER.has(word));
  return telling.length ? telling : all;
}

interface Scored {
  candidate: Candidate;
  score: number;
}

const inAnyOrder = (words: string[]) => [...words].sort().join(" ");

function score(candidate: Candidate, typed: string[], whole: string): Scored | null {
  let total = 0;
  let matched = 0;
  let onlyPlace = true;
  for (const word of typed) {
    let best = 0;
    let inPlace = false;
    for (const field of Object.keys(FIELDS) as FieldName[]) {
      for (const text of candidate.fields[field]) {
        const value = FIELDS[field] * closenessIn(word, text);
        if (value > best) {
          best = value;
          inPlace = field === "place";
        }
      }
    }
    if (best > 0) matched++;
    if (best > 0 && !inPlace) onlyPlace = false;
    total += best;
  }
  // A page's name alone finds the page, not everything on it.
  if (onlyPlace || matched * 2 < typed.length) return null;
  const { name, englishName, words, englishWords } = candidate.fields;
  if ([...name, ...englishName, ...words, ...englishWords].some((text) => inAnyOrder(text.words) === whole)) return { candidate, score: EXACT };
  let value = total / typed.length;
  const nameWords = name[0]?.words ?? [];
  value += (FULL_NAME * nameWords.filter((word) => typed.some((one) => closeness(one, word) > 0)).length) / Math.max(1, nameWords.length);
  return { candidate, score: value };
}

/** The everyday name that explains a match nothing on screen explains. */
function sayWhy({ candidate }: Scored, typed: string[]): string {
  const { name, description, words, englishWords } = candidate.fields;
  const unseen = typed.filter((word) => ![...name, ...description].some((text) => closenessIn(word, text) > 0));
  const said = [...words, ...englishWords];
  const reasons = unseen.flatMap((word) => {
    const best = said.map((text) => closenessIn(word, text)).reduce((top, value) => Math.max(top, value), 0);
    return best ? [said.find((text) => closenessIn(word, text) === best)?.text ?? ""] : [];
  });
  const shown = candidate.description ? [candidate.description] : words.map((text) => text.text).slice(0, 4);
  return candidate.description ? [...new Set([...reasons, ...shown])].join(" · ") : [...new Set([...reasons, ...shown])].join(", ");
}

/** The settings and pages a query finds, best first. At least half of its words have to match. */
export function searchSettings(query: string, language: string): SettingResult[] {
  const typed = typedWords(query);
  if (!typed.length) return [];
  const whole = inAnyOrder(wordsOf(query));
  const scored = indexFor(language)
    .map((candidate) => score(candidate, typed, whole))
    .filter((one) => one !== null)
    .sort((a, b) => b.score - a.score || Number(b.candidate.result.isPage) - Number(a.candidate.result.isPage) || a.candidate.order - b.candidate.order);
  return scored
    .filter((one) => one.score >= scored[0].score * NOISE)
    .slice(0, MOST_RESULTS)
    .map((one) => ({ ...one.candidate.result, note: sayWhy(one, typed) }));
}

/** Splits a text into parts, marking what the query matched. */
export function markMatches(text: string, query: string): { text: string; hit: boolean }[] {
  const typed = typedWords(query);
  const parts: { text: string; hit: boolean }[] = [];
  let end = 0;
  for (const found of text.matchAll(WORD)) {
    const word = fold(found[0]);
    const best = typed.filter((one) => closeness(one, word) > 0).sort((a, b) => b.length - a.length)[0];
    if (!best) continue;
    const at = word.length === found[0].length ? Math.max(0, word.indexOf(best)) : 0;
    const length = word.length === found[0].length && word.includes(best) ? best.length : found[0].length;
    parts.push({ text: text.slice(end, found.index + at), hit: false }, { text: text.slice(found.index + at, found.index + at + length), hit: true });
    end = found.index + at + length;
  }
  parts.push({ text: text.slice(end), hit: false });
  return parts.filter((part) => part.text);
}

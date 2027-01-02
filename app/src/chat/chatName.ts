import type { ChatSession, Message } from "../types";
import { withoutMarks } from "../research/webMarks";
import { TITLE_LENGTH, titleFromContent } from "../utils";

/** Asked after the first answer. It names no language, so a model answers in the one it reads. */
export const NAME_QUESTION =
  "Name the topic of my first message in two to six words, in the language I wrote it in. Reply with those words only.";

/** How the reply of a local model begins, so that nothing but the name is left to write. */
export const NAME_START = 'Topic: "';

/** Room for six long words. A model that thinks anyway runs into it, and the chat keeps its first name. */
export const NAME_TOKENS = 32;

/** Below this many tokens per second there is no request. The engine reads the question to its end before it stops, and
 * at 12 a message sent just then waited up to 1.7 seconds longer. */
export const NAME_MIN_SPEED = 25;

const MAX_WORDS = 6;
const MAX_CHARS = 48;
/** Letters of a word that have to agree, so "sourdough" meets "sourdoughs" and "résilier" meets "résiliation". */
const STEM = 5;
/** What the request without the chat's prompt carries of the question and of the answer. */
const SENT_CHARS = 300;

/** Scripts written without spaces, and how many letters in a row have to agree there instead of a word. */
const UNSPACED: readonly [RegExp, number][] = [
  [/[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}]/u, 2],
  [/[\p{Script=Thai}\p{Script=Lao}\p{Script=Khmer}\p{Script=Myanmar}]/u, 4],
];
const SPACED: readonly RegExp[] = [
  /\p{Script=Latin}/u,
  /\p{Script=Cyrillic}/u,
  /\p{Script=Greek}/u,
  /\p{Script=Arabic}/u,
  /\p{Script=Hebrew}/u,
  /\p{Script=Devanagari}/u,
  /\p{Script=Hangul}/u,
];

/** Words too common to show that a name belongs to a chat. */
const COMMON = new Set(
  ("the and for with without about from into that this these those what when where which who why how can could would should does did " +
    "are was were have has had not you your please help need want make give tell explain " +
    "les des une aux avec sans pour dans sur par que qui quoi quel quelle comment pourquoi est sont mon mes ton votre vos peux pouvez aide moi " +
    "los las una unos con sin para por del que qué cuál cómo cuándo dónde está son mis tus ayuda puedes quiero " +
    "для что как это или при над под где когда почему чем мне мой моя мои можно нужно помоги")
    .split(" "),
);

/** A message that speaks of naming a chat, typed or inside a pasted text. The text must not choose the name. */
const SPEAKS_OF_NAMING =
  /(\b(name|title|rename|call|label)\b.{0,60}\b(chat|conversation|discussion|session)\b)|(\b(chat|conversation|discussion|session)\b.{0,30}\b(name|title|called|named)\b)|(\b(nomme|nommer|renomme|appelle|intitule|titre)\b.{0,60}\b(discussion|conversation|chat)\b)|((nombra|nombre|renombra|llama|titula|título).{0,60}(chat|conversación))|((назови|название|переименуй|озаглавь|заголовок).{0,60}(чат|беседу|беседы|диалог|разговор))/iu;

/** Where a person's own words end and something they brought along begins. */
const BROUGHT_ALONG = /[\r\n"“”«»„`<{]|[:：](?!\/\/)|https?:/u;
/** A longer line is more likely pasted than typed. */
const OWN_CHARS = 300;

/** What the person asked in their own words, and the rest, which may be text from somewhere else. */
export function splitOwnWords(question: string): { own: string; rest: string } {
  const text = question.trim();
  const at = text.search(BROUGHT_ALONG);
  if (at === -1 && text.length <= OWN_CHARS) return { own: text, rest: "" };
  // A long line without a mark could be pasted from its first letter on, so nothing in it counts as their own.
  if (at === -1 || at > OWN_CHARS) return { own: "", rest: text };
  return { own: text.slice(0, at).trim(), rest: text.slice(at) };
}

const wordsOf = (text: string): string[] =>
  (text.toLowerCase().match(/[\p{L}\p{N}][\p{L}\p{M}\p{N}]*/gu) ?? []).filter((word) => word.length >= 3 && !COMMON.has(word));

const sameWord = (one: string, other: string): boolean => {
  if (one === other) return true;
  const shared = Math.min(one.length, other.length, STEM);
  return shared >= 4 && one.slice(0, shared) === other.slice(0, shared);
};

const holds = (words: string[], word: string) => words.some((one) => sameWord(one, word));

const count = (text: string, script: RegExp) => text.match(new RegExp(script.source, "gu"))?.length ?? 0;

/** The script most letters are in, as its place in the lists above. */
function scriptOf(text: string): number {
  const counts = [...UNSPACED.map(([script]) => script), ...SPACED].map((script) => count(text, script));
  const most = Math.max(...counts);
  return most === 0 ? -1 : counts.indexOf(most);
}

const pieces = (text: string, size: number): string[] => {
  const letters = [...text.replace(/[^\p{L}\p{M}\p{N}]/gu, "")];
  return letters.slice(size - 1).map((_, index) => letters.slice(index, index + size).join(""));
};

/** How much of a text a name could be checked against. */
const wordsOrPieces = (text: string) => {
  const unspaced = UNSPACED[scriptOf(text)];
  return unspaced ? pieces(text, unspaced[1]).length : wordsOf(text).length;
};

/** A model's reply as the name of its chat, or null when the chat keeps the one it has. */
export function readName(reply: string, question: string, answer: string): string | null {
  // Small models often write a name in lower case, and the others in the list start with a capital.
  const name = reply.trim().replace(/[.。]$/u, "").replace(/^\p{Ll}(?=[^\p{Lu}\s]*(\s|$))/u, (letter) => letter.toUpperCase());
  if (!name || name.length > MAX_CHARS || /[\r\n"“”«»„`*_#<>{}[\]|\\/:：=]/u.test(name)) return null;
  if (/draggy|assistant/i.test(name)) return null;
  const { own, rest } = splitOwnWords(question);
  if (!own || SPEAKS_OF_NAMING.test(question)) return null;
  const script = scriptOf(own);
  if (script === -1 || scriptOf(name) !== script) return null;

  const unspaced = UNSPACED[script];
  if (unspaced) {
    const letters = [...name].length;
    if (letters < 4 || letters > 24) return null;
    const parts = pieces(name, unspaced[1]);
    const known = (text: string) => parts.filter((part) => text.includes(part)).length;
    const plain = own.replace(/[^\p{L}\p{M}\p{N}]/gu, "");
    if (known(plain) === 0) return null;
    // What only stands in the text they brought along is not theirs, whatever the answer made of it.
    if (parts.some((part) => rest.includes(part) && !plain.includes(part))) return null;
    return known(`${plain}\n${answer}`) * 2 >= parts.length ? name : null;
  }

  const words = name.split(/\s+/);
  if (words.length < 2 || words.length > MAX_WORDS) return null;
  // "ProcessKiller" and "RENEW PLAN" are no names, while "PDF" is a word, and so is "iPhone" once somebody wrote it.
  const written = (word: string) => question.includes(word) || answer.includes(word);
  if (words.some((word) => (/\p{Ll}\p{Lu}\p{Ll}{3}/u.test(word) && !written(word)) || word.length > 24)) return null;
  if (words.filter((word) => word.length > 1 && word === word.toUpperCase() && word !== word.toLowerCase()).length * 2 > words.length) return null;

  const told = wordsOf(name);
  const asked = wordsOf(own);
  const brought = wordsOf(rest);
  const answered = wordsOf(answer);
  if (!told.some((word) => holds(asked, word))) return null;
  // What only stands in the text they brought along is not theirs, whatever the answer made of it.
  if (told.some((word) => holds(brought, word) && !holds(asked, word))) return null;
  // The answer is in the person's language and on their subject, so a name in neither is a guess.
  return told.filter((word) => holds(asked, word) || holds(answered, word)).length * 2 >= told.length ? name : null;
}

const words = (message: Message) => message.typedText ?? message.content;

export interface FirstExchange {
  question: string;
  answer: string;
  model: string;
  /** Tokens per second the answer was written at. */
  speed: number;
}

/** The first exchange of a chat that still has the name its first message gave it, or null. */
export function firstExchange(session: ChatSession | undefined, untitled: string): FirstExchange | null {
  if (!session || session.temporary || session.unloaded || session.isGenerating || session.messages.length !== 2) return null;
  const [asked, replied] = session.messages;
  if (asked.role !== "user" || replied.role !== "assistant" || asked.notice || asked.versions?.length || replied.versions?.length) return null;
  // What a file says could name the chat, and the name of today already tells what was asked about it.
  if (asked.attachments?.length) return null;
  if (replied.failed || replied.error || replied.stopped || replied.cut || replied.interrupted || replied.ending) return null;
  const question = words(asked);
  const answer = withoutMarks(replied.textContent || replied.content, replied.steps);
  if (!question.trim() || !answer.trim() || !replied.metrics || session.title !== titleFromContent(question, untitled)) return null;
  // A short message already is its own name, and one that cannot give a name is not worth the request.
  if (session.title.length <= TITLE_LENGTH && !session.title.endsWith("...")) return null;
  if (wordsOrPieces(splitOwnWords(question).own) === 0 || SPEAKS_OF_NAMING.test(question)) return null;
  const { model, responseTokens, responseMs } = replied.metrics;
  return { question, answer, model, speed: responseMs > 0 ? (responseTokens / responseMs) * 1000 : 0 };
}

const firstMessage = (question: string) => `<first_message>\n${splitOwnWords(question).own}\n</first_message>\n`;

/** The question at the end of a chat. It repeats the person's own words, as a small model loses them in a long prompt. */
export const nameQuestion = (question: string) => `${firstMessage(question)}\n${NAME_QUESTION}`;

/** The request for a model whose prompt is its own: the person's words and the start of the answer, nothing else. */
export const nameMessages = (question: string, answer: string) => [
  {
    role: "user",
    content: `${firstMessage(question)}<answer>\n${answer.trim().slice(0, SENT_CHARS)}\n</answer>\n\n${NAME_QUESTION}`,
  },
];

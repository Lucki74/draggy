/** Tells the assistant's own voice, come back through the microphone, from the user's. Echo cancellation
 * removes nearly all of it, but the detector hears what is left at a hundredth of the volume. */

/** Speech runs at about three words a second; a little more covers a fast voice. */
const WORDS_PER_SECOND = 4;
/** The cut is exact to the word or so, and the echo to neither. */
const SLACK_WORDS = 3;
/** Alike from the start for this many letters is the same word misheard: "starts" and "starting". */
const STEM_LETTERS = 4;
/** "Tests" heard as "texts". In shorter words one letter makes another word: "stop" and "step". */
const MISHEARD_LETTERS = 5;
/** From this many words on, one in five may be misheard. */
const LONG_ECHO_WORDS = 5;
const MIN_MATCHED = 0.8;
/** Letters in the right place that make two stretches sound alike: "the task" and "the tests". */
const MIN_ALIKE = 0.8;
/** Enough when the first word was heard right. */
const MIN_ALIKE_AFTER_FIRST = 0.71;
/** Below this many letters, too much sounds like something: "yes" is most of "tests". */
const MIN_LETTERS = 6;

/** Not in the reply, these are the user's: "don't run the tests" is no echo of "I'll run the tests". */
const OBJECTION = /^(no|not|cannot|.+n't|never|stop|wait|cancel|enough|hold)$/;
const STOP = /^(stop|wait|cancel|enough|hold)$/;
const QUESTION = /^(what|why|how|when|where|who|which)$/;
/** Said along with a stop: "stop it", "wait a second", "hold on". */
const FILLER = /^(it|that|please|on|now|a|second|minute|there)$/;

const wordsOf = (text: string): string[] => text.toLowerCase().replace(/’/g, "'").match(/[\p{L}\p{N}']+/gu) ?? [];

/** Whether it only asks the reply to stop. That is the user even when the reply says it too: they must always be able to. */
export function isStop(text: string): boolean {
  const words = wordsOf(text);
  return words.some((word) => STOP.test(word)) && words.every((word) => OBJECTION.test(word) || FILLER.test(word));
}

/** "No." and "What?", which a reply can begin with and a user can say over it. */
export function isRetort(text: string): boolean {
  const words = wordsOf(text);
  return words.length > 0 && words.every((word) => OBJECTION.test(word) || QUESTION.test(word));
}

function isOneLetterOff(one: string, other: string): boolean {
  if (one.length < MISHEARD_LETTERS || one.length !== other.length || one[0] !== other[0]) return false;
  return [...one].filter((letter, index) => letter !== other[index]).length === 1;
}

function isSameWord(one: string, other: string): boolean {
  if (one === other) return true;
  if (OBJECTION.test(one) || OBJECTION.test(other)) return false;
  const [short, long] = one.length <= other.length ? [one, other] : [other, one];
  // "It" and "it's", but not "can" and "can't".
  if (/^'(s|re|ll|ve|d|m)$/.test(long.startsWith(short) ? long.slice(short.length) : "")) return true;
  if (short.length < STEM_LETTERS) return false;
  return one.slice(0, STEM_LETTERS) === other.slice(0, STEM_LETTERS) || isOneLetterOff(one, other);
}

/** The heard words that do not come in this order from `start` on, with room for one that was missed. */
function strangersFrom(start: number, heard: string[], spoken: string[]): string[] {
  let at = start;
  return heard.filter((word) => {
    const next = [at, at + 1].find((index) => index < spoken.length && isSameWord(word, spoken[index]));
    at = next === undefined ? at + 1 : next + 1;
    return next === undefined;
  });
}

/** The share of the heard letters found in one stretch of `spoken` that begins with a word, or with `first`. */
function likeness(heard: string[], spoken: string[], first?: string): number {
  const lettersOf = (words: string[]) => words.join("").replaceAll("'", "");
  const letters = lettersOf(heard);
  const target = lettersOf(spoken);
  let row = new Array<number>(target.length + 1).fill(Infinity);
  let start = 0;
  for (const word of spoken) {
    if (first === undefined || word === first) row[start] = 0;
    start += lettersOf([word]).length;
  }
  // Edit distance, with the end left open.
  for (const letter of letters) {
    const next = [row[0] + 1];
    for (let at = 1; at <= target.length; at++) {
      next.push(Math.min(row[at] + 1, next[at - 1] + 1, row[at - 1] + (target[at - 1] === letter ? 0 : 1)));
    }
    row = next;
  }
  return 1 - Math.min(...row) / letters.length;
}

/** Whether `heard` only sounds like a stretch of `spoken`, which is enough when it faded together with it. */
export function soundsLikeOwnVoice(heard: string, spoken: string): boolean {
  const said = wordsOf(heard);
  const reply = wordsOf(spoken);
  if (isStop(heard) || said.join("").length < MIN_LETTERS) return false;
  if (said.some((word) => OBJECTION.test(word) && !reply.includes(word))) return false;
  return likeness(said, reply) >= MIN_ALIKE || likeness(said, reply, said[0]) >= MIN_ALIKE_AFTER_FIRST;
}

/** Whether `heard` is a stretch of `spoken`. */
export function isOwnVoice(heard: string, spoken: string): boolean {
  const said = wordsOf(heard);
  const reply = wordsOf(spoken);
  if (said.length === 0 || isStop(heard)) return false;
  // Nothing around a single word bears it out: "commit" is not "command", but "start" may be "starts".
  if (said.length === 1 && !reply.some((word) => word === said[0] || (isSameWord(word, said[0]) && (word.startsWith(said[0]) || said[0].startsWith(word))))) return false;
  const allowed = said.length < LONG_ECHO_WORDS ? 0 : said.length * (1 - MIN_MATCHED);
  return reply.some((_, start) => {
    const strangers = strangersFrom(start, said, reply);
    return strangers.length <= allowed && !strangers.some((word) => OBJECTION.test(word));
  });
}

/** The words around the place a reply had got to, which is all that an echo this long can hold. */
export function wordsAround(before: string, after: string, seconds: number): string {
  const count = Math.ceil(seconds * WORDS_PER_SECOND) + SLACK_WORDS;
  return [...wordsOf(before).slice(-count), ...wordsOf(after).slice(0, SLACK_WORDS)].join(" ");
}

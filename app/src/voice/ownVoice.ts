/** Tells the assistant's own voice, come back through the microphone, from the user's. Echo cancellation
 * removes nearly all of it, but the detector hears what is left at a hundredth of the volume. */

/** Speech runs at about three words a second; a little more covers a fast voice. */
const WORDS_PER_SECOND = 4;
/** The cut is exact to the word or so, and the echo to neither. */
const SLACK_WORDS = 3;
/** Alike from the start for this many letters is the same word misheard: "starts" and "starting". */
const STEM_LETTERS = 4;
const MIN_MATCHED = 0.75;

const wordsOf = (text: string): string[] => text.toLowerCase().replace(/’/g, "'").match(/[\p{L}\p{N}']+/gu) ?? [];

function isSameWord(one: string, other: string): boolean {
  if (one === other) return true;
  const [short, long] = one.length <= other.length ? [one, other] : [other, one];
  return (short.length >= 2 && long.startsWith(`${short}'`)) || (short.length >= STEM_LETTERS && one.slice(0, STEM_LETTERS) === other.slice(0, STEM_LETTERS));
}

/** How many of the words come in this order from `start` on, with room for one that was missed. */
function matchedFrom(start: number, heard: string[], spoken: string[]): number {
  let at = start;
  let matched = 0;
  for (const word of heard) {
    const next = [at, at + 1].find((index) => index < spoken.length && isSameWord(word, spoken[index]));
    if (next === undefined) {
      at++;
      continue;
    }
    matched++;
    at = next + 1;
  }
  return matched;
}

/** Whether `heard` is a stretch of `spoken`. */
export function isOwnVoice(heard: string, spoken: string): boolean {
  const said = wordsOf(heard);
  const reply = wordsOf(spoken);
  if (said.length === 0) return false;
  return reply.some((_, start) => matchedFrom(start, said, reply) / said.length >= MIN_MATCHED);
}

/** The words around the place a reply stopped, which is all that an echo this long can hold. */
export function wordsAround(before: string, after: string, seconds: number): string {
  const count = Math.ceil(seconds * WORDS_PER_SECOND) + SLACK_WORDS;
  return [...wordsOf(before).slice(-count), ...wordsOf(after).slice(0, SLACK_WORDS)].join(" ");
}

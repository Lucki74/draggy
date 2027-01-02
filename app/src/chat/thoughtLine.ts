/** Far more than one line shows, so a long thought is never read whole for it. */
const LINE_SOURCE = 600;

const oneLine = (text: string) => text.replace(/\s+/g, " ").trim();

/** A finished thought as one line. */
export const firstWords = (thought: string) => oneLine(thought.trimStart().slice(0, LINE_SOURCE));

/** The sentence a thought is on while it streams. One that has only just begun waits for a few words. */
export function newestWords(thought: string): string {
  const end = oneLine(thought.slice(-LINE_SOURCE));
  const starts = [...end.matchAll(/[.!?…。！？]["')\]]*\s+/gu)].map((match) => match.index + match[0].length);
  const start = starts.findLast((index) => end.length - index >= 12);
  return start === undefined ? end : end.slice(start);
}

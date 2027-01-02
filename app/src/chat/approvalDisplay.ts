/** Characters that change how the rest reads, or that nobody sees: control codes, text direction, zero width, blanks. */
// eslint-disable-next-line no-control-regex
const UNSEEN = /[\x00-\x08\x0b-\x1f\x7f-\xa0\u1680\u2000-\u200a\u2028-\u202f\u205f\u2800\u3000\ufff9-\ufffb]|(?!\ufe0f)\p{Default_Ignorable_Code_Point}|(?<!\p{Extended_Pictographic})\ufe0f/gu;
export const MANY_LINES = 7;

/** Text with its unseen characters written as their codes. */
export function visibly(text: string): string {
  return text
    .replace(/\r\n/g, "\n")
    .replace(UNSEEN, (char) => `⟨U+${char.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}⟩`);
}

/** The call as it will run, with nothing hidden: unseen characters by their code, and a run of blank lines as a count. */
export function plainly(text: string): string {
  // A press of Tab on its own would leave the card empty.
  if (/^\t+$/.test(text)) return "⟨U+0009⟩".repeat(text.length);
  return visibly(text)
    .replace(/\n(?:[^\S\n]*\n){3,}/g, (blank) => `\n⟨⏎ × ${blank.split("\n").length - 2}⟩\n`);
}

/** Where the remembered starts stand in the command, or null when one can't be pointed at: then nothing is shown,
 * because a picture of half of what is allowed would be wrong. */
export function coveredParts(command: string, starts: string[]): [number, number][] | null {
  const parts: [number, number][] = [];
  for (const start of starts) {
    const escaped = start.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const found = [...command.matchAll(new RegExp(`(?<=^|[;&|(\\n])(\\s*)${escaped}(?=$|[\\s;&|)])`, "g"))];
    if (found.length === 0) return null;
    for (const match of found) parts.push([match.index + match[1].length, match.index + match[0].length]);
  }
  return parts.sort((a, b) => a[0] - b[0]);
}

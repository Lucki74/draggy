/** The byte a terminal expects for a letter typed with Ctrl held, or the letter itself when it has none. */
export function withControl(letter: string): string {
  const code = letter.toUpperCase().charCodeAt(0);
  return code >= 64 && code <= 95 ? String.fromCharCode(code - 64) : letter;
}

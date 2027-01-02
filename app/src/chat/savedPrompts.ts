import type { SavedPrompt } from "../types";

/** A blank is a short word or phrase in braces, so JSON and code in a prompt are left alone. */
const BLANK = /\{([\p{L}\p{N}_](?:[\p{L}\p{N}_ -]{0,38}[\p{L}\p{N}_])?)\}/gu;

/** A prompt's name as typed after the slash. */
export const promptName = (value: string): string =>
  value
    .toLowerCase()
    .replace(/[^\p{L}\p{N}]+/gu, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 40);

/** Each blank once, in the order it first appears. */
export const blanksOf = (body: string): string[] => [...new Set([...body.matchAll(BLANK)].map((match) => match[1]))];

export const fillBlanks = (body: string, values: Record<string, string>): string =>
  body.replace(BLANK, (whole, name: string) => (Object.hasOwn(values, name) ? values[name] : whole));

/** Puts `body` where the typed command is, or after what was written when there is none. */
export function insertPrompt(text: string, token: { start: number; end: number } | null, body: string): { text: string; caret: number } {
  if (!token) {
    const head = text ? `${text.replace(/\s+$/, "")} ${body}` : body;
    return { text: head, caret: head.length };
  }
  const head = text.slice(0, token.start) + body;
  return { text: head + text.slice(token.end), caret: head.length };
}

/** The prompts that can be typed: a name already used by a command keeps meaning that command. */
export const usablePrompts = (prompts: SavedPrompt[], taken: ReadonlySet<string>): SavedPrompt[] =>
  prompts.filter((prompt) => !taken.has(prompt.name));

/** Drops whatever a hand-edited settings file holds that is not a prompt. */
export function sanitizeSavedPrompts(value: unknown): SavedPrompt[] {
  if (!Array.isArray(value)) return [];
  const seen = new Set<string>();
  return value.flatMap((entry) => {
    const { name, body } = (entry ?? {}) as { name?: unknown; body?: unknown };
    if (typeof name !== "string" || typeof body !== "string" || !body.trim()) return [];
    const id = promptName(name);
    if (!id || seen.has(id)) return [];
    seen.add(id);
    return [{ name: id, body }];
  });
}

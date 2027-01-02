import type { Attachment } from "../types";
import { isBinary, withoutControlChars } from "../utils";
import { parseSlashArgument } from "./slashCommands";

/** A long paste travels as a text attachment of this type, so the queue, storage and the model treat it like any file. */
const PASTED_TYPE = "text/vnd.draggy.pasted";

/** About a printed page. Shorter pastes stay in the message box, where they can be edited. */
export const LONG_PASTE_CHARS = 3000;

/** A longer paste goes on a card after a project's own command too, and is sent beside the command's prompt. */
const LONG_COMMAND_PASTE_CHARS = 8 * 1024;

type Translate = (key: string) => string;

export const isPasted = (file: Pick<Attachment, "type">): boolean => file.type === PASTED_TYPE;

export const pastedFile = (text: string, t: Translate): Attachment => ({ name: t("pastedText"), type: PASTED_TYPE, content: text });

/** What the message box holds around the caret, or around the selection a paste replaces. */
export interface PastePlace {
  before: string;
  after: string;
}

const insideCodeFence = (before: string): boolean => (before.match(/^ {0,3}```/gm) ?? []).length % 2 === 1;

/** The text a paste puts on a card, or null when it belongs in the message box: a short one, code for an open
 * fence, what a command works on, and text with U+FFFD, which a file with it would lose as binary. */
export function cardText(pasted: string, place: PastePlace, expandCommands: (text: string) => string): string | null {
  const text = withoutControlChars(pasted.replace(/\r\n?/g, "\n"));
  if (text.length < LONG_PASTE_CHARS || !text.trim() || isBinary(text)) return null;
  if (insideCodeFence(place.before)) return null;
  const line = (place.before + text + place.after).trim();
  if (parseSlashArgument(line)) return null;
  return text.length <= LONG_COMMAND_PASTE_CHARS && expandCommands(line) !== line ? null : text;
}

/** "Pasted text, 412 lines". Without the count while a large one is still being read from disk. */
export function pastedLabel({ content }: Pick<Attachment, "content">, t: Translate): string {
  if (!content) return t("pastedText");
  const lines = content.replace(/\n+$/, "").split("\n").length;
  const language = document.documentElement.lang || "en";
  const form = new Intl.PluralRules(language).select(lines) === "one" ? "one" : "other";
  return t(`pastedLines_${form}`).replace("{n}", lines.toLocaleString(language));
}

/** Names the files of a message in one line, as the queue shows them. */
export const fileNames = (files: Attachment[], t: Translate): string =>
  files.map((file) => (isPasted(file) ? pastedLabel(file, t) : file.name)).join(", ");

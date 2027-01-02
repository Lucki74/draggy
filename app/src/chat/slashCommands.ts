import { skillCommandMatches } from "../skills/skills";
import type { InstalledSkill, SavedPrompt } from "../types";
import { usablePrompts } from "./savedPrompts";
import { usableCustomCommands, type CustomCommand } from "./customCommands";

/** The slash commands. `label` is a translation key, so the menu reads in the user's language while
 * "/new" stays "/new" whatever the interface is set to. */
export interface SlashCommand {
  id: string;
  label: string;
  /** The side it belongs to. Missing means both Chat and Code offer it. */
  only?: "chat" | "code";
  /** Written with a value after it, like "/compact-limit 20k". Picking it from the menu fills in
   * the command and leaves the value to be typed. */
  takesArgument?: boolean;
  /** Set for a skill, whose description stands in for a translated label. */
  description?: string;
  /** Short tag shown before a custom command's row, like "agent". */
  badge?: string;
}

export const SLASH_COMMANDS: SlashCommand[] = [
  { id: "new", label: "newDiscussion" },
  { id: "model", label: "model" },
  { id: "web", label: "webSearch" },
  { id: "think", label: "effort" },
  { id: "voice", label: "voiceInput" },
  { id: "files", label: "addFiles" },
  { id: "compact", label: "compactConversation" },
  { id: "compact-limit", label: "compactLimitCommand", takesArgument: true },
  { id: "image", label: "generateImageCommand", takesArgument: true },
  { id: "settings", label: "settings" },
  { id: "prompts", label: "slashPrompts" },
  { id: "permissions", label: "permissionMode", only: "code" },
  { id: "memory", label: "memoryPage", only: "code" },
  { id: "init", label: "initProject", only: "code" },
];

/** Names a custom command may not use: built-in commands and installed skills. */
export function takenCommandIds(skills: InstalledSkill[] = []): Set<string> {
  return new Set([...SLASH_COMMANDS.map((command) => command.id), ...skills.map((skill) => skill.id.toLowerCase())]);
}

/** The custom commands that can be typed: the menu and the send path both use this list. */
export function usableCommands(custom: CustomCommand[], skills: InstalledSkill[] = []): CustomCommand[] {
  return usableCustomCommands(custom, takenCommandIds(skills));
}

/** What the composer is asking for. A space closes the menu: "/dev/null is not a file" is a
 * sentence, and Enter must send it rather than run a command. */
export function slashQueryFor(input: string): string | null {
  if (!input.startsWith("/")) return null;
  if (/\s/.test(input)) return null;
  return input.slice(1).toLowerCase();
}

/** The /word the caret is in or ends, anywhere in the message. It starts the text or follows a space,
 * holds no second slash (that is a path) and sits outside backticks. `query` is what was typed up to
 * the caret. */
export interface SlashToken {
  start: number;
  end: number;
  query: string;
}

export function slashTokenAt(text: string, caret: number): SlashToken | null {
  const at = Math.min(Math.max(caret, 0), text.length);
  let start = at;
  while (start > 0 && !/\s/.test(text[start - 1])) start -= 1;
  let end = at;
  while (end < text.length && !/\s/.test(text[end])) end += 1;

  if (!/^\/[^/`]*$/.test(text.slice(start, end))) return null;
  if ((text.slice(0, start).match(/`/g) ?? []).length % 2 === 1) return null;

  return { start, end, query: text.slice(start + 1, at).toLowerCase() };
}

/** The token swapped for a command, with a space after it unless one is already there. The caret goes
 * past that space. */
export function replaceSlashToken(text: string, token: SlashToken, id: string): { text: string; caret: number } {
  const spaced = /\s/.test(text[token.end] ?? "");
  const head = `${text.slice(0, token.start)}/${id}`;
  const tail = spaced ? text.slice(token.end) : ` ${text.slice(token.end)}`;

  return { text: head + tail, caret: head.length + 1 };
}

/** The text without a command that has run. What was written around it stays. */
export const withoutSlashToken = (text: string, token: SlashToken): string =>
  text.slice(0, token.start) + text.slice(token.end).trimStart();

/** The stretches of a message that run a command, for the chip drawn behind them: a skill anywhere,
 * a built-in command only as the first word. */
export function commandRanges(
  text: string,
  options: { surface?: "chat" | "code"; skills?: InstalledSkill[] } = {},
): Array<[number, number]> {
  const ranges: Array<[number, number]> = skillCommandMatches(text, options.skills ?? []).map((one) => [one.start, one.end]);

  const lead = /^\/([a-z-]+)(?=\s|$)/i.exec(text);
  const surface = options.surface ?? "chat";
  const builtIn = lead && SLASH_COMMANDS.find((command) => command.id === lead[1].toLowerCase() && (!command.only || command.only === surface));
  if (builtIn && !ranges.some(([start]) => start === 0)) ranges.unshift([0, lead![0].length]);

  return ranges.sort((a, b) => a[0] - b[0]);
}

/** The text cut at the edges of the ranges, each part marked as a chip or not. */
export function chipSegments(text: string, ranges: Array<[number, number]>): Array<{ text: string; chip: boolean }> {
  const parts: Array<{ text: string; chip: boolean }> = [];
  let at = 0;
  for (const [start, end] of ranges) {
    if (start < at) continue;
    if (start > at) parts.push({ text: text.slice(at, start), chip: false });
    parts.push({ text: text.slice(start, end), chip: true });
    at = end;
  }
  if (at < text.length) parts.push({ text: text.slice(at), chip: false });
  return parts;
}

/** Skills as commands, after the built-in ones. A skill named like a built-in command is left out,
 * since typing it runs the command. */
export function skillCommands(skills: InstalledSkill[]): SlashCommand[] {
  const taken = new Set(SLASH_COMMANDS.map((command) => command.id));

  return skills
    .filter((skill) => !taken.has(skill.id.toLowerCase()))
    .map((skill) => ({
      id: skill.id,
      label: "",
      // The menu has one line per command; the full description is on the Skills page.
      description: skill.summary || skill.description,
      takesArgument: true,
    }));
}

export function matchSlashCommands(
  input: string,
  options: { surface?: "chat" | "code"; skills?: InstalledSkill[]; custom?: CustomCommand[]; prompts?: SavedPrompt[]; caret?: number } = {},
): SlashCommand[] {
  const token = slashTokenAt(input, options.caret ?? input.length);
  if (!token) return [];
  const { query } = token;

  const surface = options.surface ?? "chat";

  // Only a skill makes sense inside a sentence; "/new" there would mean nothing.
  const builtIn =
    token.start > 0
      ? []
      : SLASH_COMMANDS.filter((command) => (!command.only || command.only === surface) && command.id.startsWith(query));
  const skills = skillCommands(options.skills ?? []).filter((command) =>
    command.id.toLowerCase().startsWith(query),
  );

  const custom = usableCommands(options.custom ?? [], options.skills ?? [])
    .filter((command) => command.id.startsWith(query))
    .map((command) => ({
      id: command.id,
      label: "",
      description: command.description,
      takesArgument: true,
      ...(command.kind === "agent" ? { badge: "agent" } : {}),
    }));

  const taken = takenCommandIds(options.skills);
  for (const command of options.custom ?? []) taken.add(command.id);
  const prompts = usablePrompts(options.prompts ?? [], taken)
    .filter((prompt) => prompt.name.startsWith(query))
    .map((prompt) => ({ id: prompt.name, label: "", description: prompt.body.split("\n")[0], badge: "prompt" }));

  return [...builtIn, ...skills, ...custom, ...prompts];
}

/** A command typed with a value, like "/compact-limit 20k", read after the space closed the menu.
 * Other text starting with a slash is a message. */
export function parseSlashArgument(
  input: string,
): { id: string; argument: string } | null {
  const match = /^\/([a-z-]+)\s+(.+)$/i.exec(String(input || "").trim());
  if (!match) return null;

  const id = match[1].toLowerCase();
  const command = SLASH_COMMANDS.find((one) => one.id === id);
  if (!command?.takesArgument) return null;

  return { id, argument: match[2].trim() };
}

/** The built-in command a line consists of, like "/model". One that needs a value, or text after the name, makes it a message. */
export function bareCommand(line: string, surface: "chat" | "code"): string | null {
  const id = /^\/([a-z-]+)$/i.exec(line)?.[1].toLowerCase();
  const command = SLASH_COMMANDS.find((one) => one.id === id && (!one.only || one.only === surface));
  return command && !command.takesArgument ? command.id : null;
}

/** Keeps a highlighted row inside the list as the list shrinks under it. */
export function clampSlashIndex(index: number, count: number): number {
  if (count <= 0) return 0;
  return Math.min(Math.max(index, 0), count - 1);
}

import type { CommandFile, SearchStep } from "../types";

/** Which files the reader gets to see below an answer whose commands left some. */

const MOST = 3;

type Shown = { files: CommandFile[] } | { folder: string; count: string; workspaceId: string };

/** The deepest folder all of them are in. */
function sharedFolder(paths: string[]): string {
  const [first, ...others] = paths.map((path) => path.split(/[\\/]/).slice(0, -1));
  const depth = first.findIndex((part, index) => others.some((parts) => parts[index] !== part));
  const parts = depth < 0 ? first : first.slice(0, depth);
  return paths[0].slice(0, parts.join("/").length) || "/";
}

/** Each file once, however many commands touched it. More than a few become one line for their folder. */
export function filesToShow(steps: SearchStep[]): Shown | null {
  const drawn = new Set(steps.map((step) => step.image?.path).filter(Boolean));
  const files = new Map<string, CommandFile>();
  for (const step of steps) for (const file of step.commandFiles?.files ?? []) if (!drawn.has(file.path)) files.set(file.path, file);
  const list = [...files.values()];
  if (list.length === 0) return null;
  const more = steps.some((step) => step.commandFiles?.more);
  if (list.length <= MOST && !more) return { files: list };
  return { folder: sharedFolder(list.map((file) => file.path)), count: `${list.length}${more ? "+" : ""}`, workspaceId: list[0].workspaceId };
}

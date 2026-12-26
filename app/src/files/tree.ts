import type { DirectoryEntry } from "../types";

/** Explorer path helpers, kept out of components for testing. They accept either separator, since
 * the main process answers in its own. */

export const SEPARATOR = /[\\/]/;

export function splitPath(target: string): string[] {
  return String(target).split(SEPARATOR).filter(Boolean);
}

/** The name of a file or folder, without the path to it. */
export function baseName(target: string): string {
  const parts = splitPath(target);
  return parts[parts.length - 1] || String(target);
}

/** The folder something is in. Empty when there is nothing above it. */
export function parentOf(target: string): string {
  const text = String(target).replace(/[\\/]+$/, "");
  const cut = Math.max(text.lastIndexOf("/"), text.lastIndexOf("\\"));
  return cut <= 0 ? "" : text.slice(0, cut);
}

/** Joins with the separator the path already uses, so Windows stays Windows. */
export function joinPath(base: string, name: string): string {
  if (!base) return name;
  const separator = base.includes("\\") && !base.includes("/") ? "\\" : "/";
  return `${base.replace(/[\\/]+$/, "")}${separator}${name}`;
}

export function isInsideRoot(root: string, target: string): boolean {
  const normalise = (value: string) =>
    value.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();

  const from = normalise(root);
  const to = normalise(target);

  return to === from || to.startsWith(`${from}/`);
}

/** Forward slashes, without the `\\?\` prefix Windows puts on canonical paths. */
function plainPath(p: string): string {
  return p.replace(/\\/g, "/").replace(/^\/\/\?\/(UNC\/)?/i, (_m, unc) => (unc ? "//" : ""));
}

/** `target` from `root`, with forward slashes, as the model and the @ picker write paths. */
export function relativePath(root: string, target: string): string {
  const from = plainPath(root).replace(/\/+$/, "");
  const to = plainPath(target);
  return to.toLowerCase().startsWith(`${from.toLowerCase()}/`) ? to.slice(from.length + 1) : to;
}

/** Where `target` is below the project folder, for comparing. The folder may go by several names, since a
 * listing answers with its real path and the watcher with the path as written. Null when outside. */
function keyBelow(roots: readonly string[], target: string): string | null {
  const plainKey = (path: string) => plainPath(path).replace(/\/+$/, "").toLowerCase();
  const key = plainKey(target);
  for (const root of roots.map(plainKey)) {
    if (key === root) return "";
    if (key.startsWith(`${root}/`)) return key.slice(root.length + 1);
  }
  return null;
}

/** The open folders a change on disk can alter: the one it is in, itself and those below it. All of
 * them when the change names no path, or one outside the project folder. */
export function foldersToReload(
  open: Iterable<string>,
  roots: readonly string[],
  change: { path?: string; from?: string },
): string[] {
  const folders = [...open];
  const named = [change.path, change.from].filter((path) => !!path) as string[];
  const changed = named.map((path) => keyBelow(roots, path)).filter((key) => key !== null);
  if (changed.length === 0 || changed.length < named.length) return folders;

  return folders.filter((folder) => {
    const key = keyBelow(roots, folder);
    if (key === null) return true;
    return changed.some((item) => item === "" || key === item || key === parentOf(item) || key.startsWith(`${item}/`));
  });
}

export interface Crumb {
  name: string;
  path: string;
}

/** The trail from the project folder down to what is open. The first crumb is the project itself,
 * named after its folder rather than its whole path. */
export function breadcrumbs(root: string, target: string): Crumb[] {
  if (!root) return [];
  if (!target || !isInsideRoot(root, target)) {
    return [{ name: baseName(root), path: root }];
  }

  const rest = String(target)
    .slice(String(root).length)
    .split(SEPARATOR)
    .filter(Boolean);

  const crumbs: Crumb[] = [{ name: baseName(root), path: root }];
  let walked = root;

  for (const part of rest) {
    walked = joinPath(walked, part);
    crumbs.push({ name: part, path: walked });
  }

  return crumbs;
}

/** Folders first, then files, each alphabetically and ignoring case. */
export function sortEntries(entries: DirectoryEntry[]): DirectoryEntry[] {
  return [...entries].sort((a, b) => {
    if (a.isDirectory !== b.isDirectory) return a.isDirectory ? -1 : 1;
    return a.name.localeCompare(b.name, undefined, { sensitivity: "base" });
  });
}

/** Generated and hidden things, folded away by default. The user can still ask for them; this only
 * decides what the tree opens with. */
const NOISE = new Set([
  "node_modules",
  "dist",
  "build",
  "out",
  "target",
  "coverage",
  "__pycache__",
  ".venv",
  "venv",
]);

export function isNoise(name: string): boolean {
  return NOISE.has(name) || (name.startsWith(".") && name !== ".github");
}

export function partitionEntries(entries: DirectoryEntry[]): {
  shown: DirectoryEntry[];
  folded: DirectoryEntry[];
} {
  const sorted = sortEntries(entries);

  return {
    shown: sorted.filter((entry) => !isNoise(entry.name)),
    folded: sorted.filter((entry) => isNoise(entry.name)),
  };
}

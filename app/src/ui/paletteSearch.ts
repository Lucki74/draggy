import { fold } from "../utils";
import type { PaletteItem } from "./CommandPalette";

/** How well a name answers what was typed, 0 the best: it starts with it, a word in it does, it holds every word,
 * or only the heading, the text beside it or another name of it matches. */
function rank(item: PaletteItem, typed: string, words: string[]): number {
  const label = fold(item.label);
  if (label.startsWith(typed)) return 0;
  if (label.split(/[\s/:._-]+/).some((word) => word.startsWith(typed))) return 1;
  return words.every((word) => label.includes(word)) ? 2 : 3;
}

/** The entries holding every typed word, with or without its accents, kept in their groups. The group with the best match leads, so Enter takes it. */
export function matchItems(items: PaletteItem[], query: string): PaletteItem[] {
  const typed = fold(query.trim());
  const words = typed.split(/\s+/);
  const groups = new Map<string, { item: PaletteItem; rank: number }[]>();
  for (const item of items) {
    const text = fold(`${item.category}: ${item.label} ${item.hint ?? ""} ${item.meta ?? ""} ${item.words ?? ""}`);
    if (!words.every((word) => text.includes(word))) continue;
    const group = groups.get(item.category) ?? [];
    group.push({ item, rank: rank(item, typed, words) });
    groups.set(item.category, group);
  }
  return [...groups.values()]
    .map((group) => group.sort((a, b) => a.rank - b.rank))
    .sort((a, b) => a[0].rank - b[0].rank)
    .flatMap((group) => group.map((one) => one.item));
}

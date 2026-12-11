/** A saved favorites list as model names, each once, in the order they were starred. Anything but a
 * list reads as empty, since the settings file can be edited by hand. */
export function sanitizeFavoriteModels(raw: unknown): string[] {
  if (!Array.isArray(raw)) return [];
  const names = raw.filter((entry): entry is string => typeof entry === "string").map((entry) => entry.trim());
  return [...new Set(names.filter(Boolean))];
}

/** Stars a model at the end of the list, or unstars it when it is already there. */
export function toggleFavoriteModel(current: readonly string[] | undefined, modelId: string): string[] {
  const list = sanitizeFavoriteModels(current);
  const name = modelId.trim();
  if (!name) return list;
  return list.includes(name) ? list.filter((entry) => entry !== name) : [...list, name];
}

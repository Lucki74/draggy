/** How to turn a value the device holds into the current one, so a growing reply is not sent again on every update. */
export type Delta =
  | { set: unknown }
  | { append: string }
  | { length: number; items: [number, Delta][] }
  | { fields: [string, Delta][]; removed: string[] };

const isObject = (value: unknown): value is object => typeof value === "object" && value !== null;

/** Only what survives JSON: a key set to undefined never reaches the device. */
const fieldsOf = (value: object) => new Map(Object.entries(value).filter(([, inner]) => inner !== undefined));

/** Half of a character split across two messages is not valid text, and the link refuses it. */
const endsInsideCharacter = (value: string) => /[\uD800-\uDBFF]$/.test(value);

/** What changed between two JSON values, or null when they are equal. */
export function deltaBetween(held: unknown, next: unknown): Delta | null {
  if (held === next) return null;
  if (typeof held === "string" && typeof next === "string" && held && next.startsWith(held) && !endsInsideCharacter(held))
    return { append: next.slice(held.length) };
  if (Array.isArray(held) && Array.isArray(next)) {
    const items = next.flatMap((item, index): [number, Delta][] => {
      const delta = index < held.length ? deltaBetween(held[index], item) : { set: item };
      return delta ? [[index, delta]] : [];
    });
    return items.length || held.length !== next.length ? { length: next.length, items } : null;
  }
  if (!isObject(held) || !isObject(next) || Array.isArray(held) || Array.isArray(next)) return { set: next };
  const before = fieldsOf(held);
  const after = fieldsOf(next);
  const fields = [...after].flatMap(([key, value]): [string, Delta][] => {
    const delta = before.has(key) ? deltaBetween(before.get(key), value) : { set: value };
    return delta ? [[key, delta]] : [];
  });
  const removed = [...before.keys()].filter((key) => !after.has(key));
  return fields.length || removed.length ? { fields, removed } : null;
}

/** The other half of `deltaBetween`. It changes nothing in place, and what did not change keeps its identity. */
export function applyDelta(held: unknown, delta: Delta): unknown {
  if ("set" in delta) return delta.set;
  if ("append" in delta) return `${held as string}${delta.append}`;
  if ("items" in delta) {
    const list = (held as unknown[]).slice(0, delta.length);
    for (const [index, inner] of delta.items) list[index] = applyDelta(list[index], inner);
    return list;
  }
  const fields = fieldsOf(held as object);
  for (const key of delta.removed) fields.delete(key);
  for (const [key, inner] of delta.fields) fields.set(key, applyDelta(fields.get(key), inner));
  return Object.fromEntries(fields);
}

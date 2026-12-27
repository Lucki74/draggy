/** What a scene may ask for. The app draws the draft in its own process, so a wrong number in a reply must never cost
 * more than this. What goes beyond is left out quietly. */
export const LIMITS = {
  shapes: 600,
  triangles: 400_000,
  depth: 32,
  /** Of a surface or a field of bars. Every bar counts as a shape as well. */
  rowsOrColumns: 200,
  surfaceCells: 10_000,
  pathPlaces: 200,
  teeth: 200,
  springTurns: 40,
  animations: 12,
  attributes: 60,
  /** Surfaces a shape may come to rest on. */
  grounds: 8,
  lamps: 4,
  number: 1e5,
  smallest: 1e-3,
  labelCharacters: 160,
  /** More than any scene has, or it would look all of them up again for every picture. */
  keptColors: 5000,
  keptMeshes: 300,
  /** Brighter than this, the faces of a white box run into one. */
  sunPower: 1.2,
  lampPower: 4,
} as const;

/** A number from a reply: finite and of a sane size. */
export function finite(value: number, fallback = 0): number {
  if (Number.isNaN(value)) return fallback;
  return Math.min(LIMITS.number, Math.max(-LIMITS.number, value));
}

/** A size that is never nothing, or a shape could not be turned back into its own measures. */
export function notZero(value: number): number {
  if (Math.abs(value) >= LIMITS.smallest) return value;
  return value < 0 ? -LIMITS.smallest : LIMITS.smallest;
}

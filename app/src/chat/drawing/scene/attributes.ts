import { finite, LIMITS } from "./limits";
import type { Vector } from "./numbers";

/** Numbers and names in the attributes of a reply. A small model writes them in many ways, and some are broken. */

const LONGEST_NUMBER = 24;

const UNITS: Record<string, number> = { "%": 0.01, cm: 0.01, mm: 0.001 };
/** One number of a size or a place: "40%" and "40cm" are 0.4. */
export function measureOf(text: string): number {
  const unit = text.match(/^[-+]?[\d.]+\s*(%|cm|mm)$/)?.[1];
  return unit ? parseFloat(text) * UNITS[unit] : parseFloat(text);
}
/** Where only one number can stand, a comma in it is a decimal one. */
export const measureAlone = (text: string) => measureOf(/^\s*[-+]?\d*,\d+\s*$/.test(text) ? text.replace(",", ".") : text.trim());

/** Takes "1 2 3", "1, 2, 3", "x: 1; y: 2" and "{x: 1, y: 2}". A broken number keeps its place and gets the fallback. */
export function numbersIn(text: string | null | undefined, most: number, fallbackAt: (index: number) => number = () => 0, read = parseFloat): number[] {
  const parts = (text ?? "")
    .slice(0, most * LONGEST_NUMBER)
    .replace(/[a-z]+\s*:/gi, " ")
    .split(/[\s,;{}"]+/)
    .filter(Boolean);
  return parts.slice(0, most).map((part, index) => finite(read(part), fallbackAt(index)));
}

/** Three numbers. One alone stands for all three where the fallback is a scale. */
export function vectorIn(text: string | null | undefined, fallback: Vector): Vector {
  const numbers = numbersIn(text, 3, (index) => fallback[index], measureOf);
  if (!numbers.length) return fallback;
  const missing = (axis: number) => (fallback[0] === 1 ? numbers[0] : fallback[axis]);
  return [numbers[0], numbers[1] ?? missing(1), numbers[2] ?? missing(2)];
}

/** "property: rotation; to: 0 360 0", as A-Frame writes several values into one attribute. */
export function pairsIn(text: string | null | undefined): Partial<Record<string, string>> {
  const pairs = (text ?? "").split(";").map((pair) => {
    const colon = pair.indexOf(":");
    return colon < 0 ? ["", ""] : [pair.slice(0, colon).trim(), pair.slice(colon + 1).trim()];
  });
  return Object.fromEntries(pairs);
}

/** The first id or class in a text. A bare name is taken as an id. Nothing else ever reaches querySelector. */
export function selectorIn(text: string | null | undefined): string | null {
  const name = text?.match(/^\s*([#.]?[A-Za-z_][\w-]*)/)?.[1];
  if (!name) return null;
  return /^[#.]/.test(name) ? name : `#${name}`;
}

export const numberOf = (element: Element, name: string) => finite(parseFloat(element.getAttribute(name) ?? ""));

export const namesOf = (element: Element, name: string) =>
  (element.getAttribute(name) ?? "")
    .split(/\s*,\s*/)
    .filter(Boolean)
    .slice(0, LIMITS.rowsOrColumns);

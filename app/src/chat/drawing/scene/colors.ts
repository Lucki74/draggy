import { finite, LIMITS } from "./limits";
import { mapVector, type Vector } from "./numbers";

export const FIRST_SERIES = "var(--series-1)";

/** Only these functions may stand in a background or a colour. One with anything else is dropped as a whole. */
const PAINT_FUNCTIONS = /^((repeating-)?(linear|radial|conic)-gradient|rgba?|hsla?|hwb|lab|lch|oklab|oklch|color|color-mix|var|calc)$/i;
const isHarmless = (text: string) => /^[\w\s.,%#()+*/-]*$/.test(text) && [...text.matchAll(/([\w-]*)\s*\(/g)].every(([, name]) => PAINT_FUNCTIONS.test(name));
/** c65d3b, and 0xc65d3b as a script would write it. */
const withSign = (text: string) => text.replace(/^(0x)?([0-9a-f]{6})$/i, "#$2");
const NOT_A_COLOR = /^(inherit|initial|unset|revert|revert-layer|currentcolor)$/i;
/** Models write "light green" as one speaks. */
const SPOKEN = /^(light|dark|medium|pale|deep|hot) (?=\w+$)/i;

const LONGEST_BACKGROUND = 400;

export const brightnessOf = ([red, green, blue]: Vector) => 0.3 * red + 0.6 * green + 0.1 * blue;

/** A sky may be a colour or a gradient. An address would load something, so it is no sky. */
export function backgroundIn(view: typeof globalThis, text: string | null): string {
  const written = (text ?? "")
    .replace(/^\s*color:\s*/, "")
    .trim()
    .slice(0, LONGEST_BACKGROUND);
  const background = withSign(written);
  if (!isHarmless(background)) return "";
  const isGradient = /^[\w-]*gradient\(/i.test(background) && view.CSS.supports("background-image", background);
  return isGradient || view.CSS.supports("color", background) ? background : "";
}

interface Mixture {
  tone: Vector;
  opacity: number;
}

export interface Palette {
  /** Red, green and blue from 0 to 1. What is no colour gets the first one of the page. */
  toneOf(text: string): Vector;
  opacityOf(text: string): number;
  /** The one colour that says most about a sky. */
  mainColorOf(background: string): string | null;
  /** The theme has changed. */
  forget(): void;
}

/** Reads colours the way the page under the scene would, its variables included. */
export function createPalette(view: Window & typeof globalThis, probe: HTMLElement): Palette {
  const known = new Map<string, Mixture>();
  const point = view.document.createElement("canvas");
  point.width = point.height = 1;

  /** Newer formats come back from the browser as they were written. A canvas turns them into plain numbers. */
  const drawn = (color: string): Mixture => {
    const pen = point.getContext("2d", { willReadFrequently: true });
    if (!pen) return { tone: [0.8, 0.8, 0.8], opacity: 1 };
    pen.clearRect(0, 0, 1, 1);
    pen.fillStyle = "#c8c8c8";
    pen.fillStyle = color;
    pen.fillRect(0, 0, 1, 1);
    const [red, green, blue, opacity] = pen.getImageData(0, 0, 1, 1).data;
    return { tone: [red / 255, green / 255, blue / 255], opacity: opacity / 255 };
  };

  const read = (text: string): Mixture => {
    const color = withSign(text.trim()).replace(SPOKEN, "$1");
    const isColor = isHarmless(color) && view.CSS.supports("color", color) && !NOT_A_COLOR.test(color);
    probe.style.color = "";
    probe.style.color = isColor ? color : FIRST_SERIES;
    const shown = (probe.ownerDocument.defaultView ?? view).getComputedStyle(probe).color;
    const isShare = shown.startsWith("color(srgb ");
    if (!isShare && !shown.startsWith("rgb")) return drawn(shown);
    const [red, green, blue, opacity = 1] = (shown.match(/-?[\d.]+(e-?\d+)?/g) ?? []).map((value) => finite(Number(value)));
    const tone: Vector = [red ?? 200, green ?? 200, blue ?? 200];
    return { tone: isShare ? tone : mapVector(tone, (value) => value / 255), opacity };
  };

  const mixtureOf = (text: string): Mixture => {
    const before = known.get(text);
    if (before) return before;
    if (known.size > LIMITS.keptColors) known.clear();
    const mixture = read(text);
    known.set(text, mixture);
    return mixture;
  };

  return {
    toneOf: (text) => mixtureOf(text).tone,
    opacityOf: (text) => mixtureOf(text).opacity,
    mainColorOf(background) {
      if (view.CSS.supports("color", background)) return background;
      const parts = background.match(/#[0-9a-f]{3,8}|\b(rgb|hsl)a?\([^()]*\)|\b[a-z]+\b(?!-|\()/gi) ?? [];
      return parts.find((part) => view.CSS.supports("color", part) && !/^(to|at|in)$/i.test(part)) ?? null;
    },
    forget: () => known.clear(),
  };
}

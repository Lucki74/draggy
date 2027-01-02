import { contrast, mix, toHex, toRgb, type Rgb } from "./color";

/** The seven accents, from the Okabe-Ito colour-blind-safe palette. The first is the default. */
export const ACCENTS = [
  { id: "vermilion", color: "#D55E00" },
  { id: "blue", color: "#0072B2" },
  { id: "orange", color: "#E69F00" },
  { id: "green", color: "#009E73" },
  { id: "pink", color: "#CC79A7" },
  { id: "sky", color: "#56B4E9" },
  { id: "yellow", color: "#F0E442" },
] as const;

export type AccentId = (typeof ACCENTS)[number]["id"];
export const DEFAULT_ACCENT: AccentId = "vermilion";

/** The lowest-contrast surfaces the accent text sits on in Light and Dark: their `--bg-panel`. */
const PAGE = { light: "#f5f5f5", dark: "#1e1e1e" };
const AA = 4.5;

/** Moves the colour toward `target` until it reads at AA on `page`. */
function readable(color: Rgb, page: Rgb, target: Rgb): Rgb {
  let out = color;
  for (let step = 0; step < 20 && contrast(out, page) < AA; step++) out = mix(out, target, 0.1);
  return out;
}

/** An accent id's colour. A theme pack may pass its own `#rrggbb` instead of an id. */
export function accentColor(id: string | undefined): string {
  const known = ACCENTS.find((one) => one.id === id);
  if (known) return known.color;
  return id && /^#[0-9a-f]{6}$/i.test(id) ? id : ACCENTS[0].color;
}

/** Every accent variable for one accent in one theme. Soft, ink and hover come from the colour.
 * `panel` is a colour theme's own lowest-contrast surface. */
export function accentVars(id: string | undefined, dark: boolean, panel?: string) {
  const base = toRgb(accentColor(id));
  const white: Rgb = [255, 255, 255];
  const black: Rgb = [0, 0, 0];
  const page = toRgb(panel ?? (dark ? PAGE.dark : PAGE.light));
  const text = contrast(base, white) >= contrast(base, black) ? white : black;
  return {
    "--accent": toHex(base),
    "--accent-text": toHex(text),
    "--accent-ink": toHex(readable(base, page, dark ? white : black)),
    "--accent-soft": toHex(mix(page, base, dark ? 0.2 : 0.14)),
    "--accent-hover": toHex(mix(base, dark ? white : black, 0.14)),
    // The ember ramp (spark, caret, fuse, hearth) and keyword colour follow the accent.
    "--ember-1": toHex(mix(base, white, dark ? 0.7 : 0.35)),
    "--ember-2": toHex(base),
    "--ember-3": toHex(mix(base, black, 0.25)),
    "--ember-glow": `rgba(${base.map(Math.round).join(", ")}, ${dark ? 0.22 : 0.16})`,
    "--syn-keyword": toHex(readable(base, page, dark ? white : black)),
    // Focus rings and primary buttons, so the choice shows in the controls used most.
    "--focus": toHex(readable(base, page, dark ? white : black)),
    "--action-bg": toHex(base),
    "--action-fg": toHex(text),
  };
}

export function applyAccent(id: string | undefined, dark: boolean, panel?: string) {
  for (const [name, value] of Object.entries(accentVars(id, dark, panel))) document.body.style.setProperty(name, value);
}

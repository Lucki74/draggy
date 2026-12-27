import { brightnessOf } from "./colors";
import { mapVector } from "./numbers";
import type { Stage } from "./stage";

const BRIGHT = 0.45;
const DARK_TEXT = "#15181b";
const LIGHT_TEXT = "#f1f3f5";

/** Over a sky of its own the names go by that sky and not by the app. */
export function skyLook({ palette, sky }: Pick<Stage, "palette" | "sky">): { text: string | null; variables: Record<string, string | null> } {
  const main = palette.mainColorOf(sky);
  if (!main) return { text: null, variables: { "--canvas": null, "--text": null, "--raised": null, "--line": null } };
  const tone = palette.toneOf(main);
  const own = `rgb(${mapVector(tone, (value) => Math.round(value * 255))})`;
  const text = brightnessOf(tone) > BRIGHT ? DARK_TEXT : LIGHT_TEXT;
  return { text, variables: { "--canvas": own, "--text": text, "--raised": own, "--line": `color-mix(in srgb,${text} 25%,${own})` } };
}

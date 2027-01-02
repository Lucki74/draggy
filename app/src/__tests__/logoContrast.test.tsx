// @vitest-environment jsdom
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { COLOR_THEMES } from "../app/themes";
import { ProviderIcon } from "../providers/ProviderIcon";

/** Every logo drawn in colours of its own can be seen on a dark ground too. */

const ICONS = join(__dirname, "../providers/icons");
/** What a menu is painted on in each dark theme. */
const DARK_GROUNDS = ["#1f2225", ...COLOR_THEMES.filter((theme) => theme.dark).map((theme) => theme.raised)];
const COLOURED = readdirSync(ICONS).filter((file) => file.endsWith(".svg")).map((file) => file.slice(0, -4));

const channels = (hex: string) => {
  const digits = hex.length === 4 ? [...hex.slice(1)].map((digit) => digit + digit) : (hex.slice(1).match(/../g) ?? []);
  return digits.slice(0, 3).map((pair) => parseInt(pair, 16));
};
const light = (rgb: number[]) => {
  const [red, green, blue] = rgb.map((value) => (value / 255 <= 0.03928 ? value / 255 / 12.92 : ((value / 255 + 0.055) / 1.055) ** 2.4));
  return 0.2126 * red + 0.7152 * green + 0.0722 * blue;
};
const contrast = (one: number[], other: number[]) => {
  const [low, high] = [light(one), light(other)].sort((a, b) => a - b);
  return (high + 0.05) / (low + 0.05);
};

afterEach(cleanup);

describe("a logo", () => {
  it.each(COLOURED)("%s stands out in the dark themes", (name) => {
    const { container } = render(<ProviderIcon type={name} name={name} />);
    const icon = container.firstElementChild!;
    const colours = readFileSync(join(ICONS, `${name}.svg`), "utf8").match(/#(?:[0-9a-f]{6}|[0-9a-f]{3})\b/gi) ?? [];
    // One in a single colour is painted with the theme's own text colour.
    if (icon.tagName !== "IMG" || colours.length === 0) return;
    const lift = icon.classList.contains("dark-ink") ? 2 : 1;
    for (const ground of DARK_GROUNDS) {
      const best = Math.max(...colours.map((colour) => contrast(channels(colour).map((value) => Math.min(255, value * lift)), channels(ground))));
      expect(best).toBeGreaterThan(1.9);
    }
  });

  it("of Gemma has no line too thin for 16 pixels", () => {
    const svg = readFileSync(join(ICONS, "gemma.svg"), "utf8");
    expect([...svg.matchAll(/stroke-width="([\d.]+)"/g)].every(([, width]) => Number(width) >= 1)).toBe(true);
    // The star is one plain shape. Lines drawn as outlines came out a tenth of a pixel wide.
    expect(svg.match(/ d="([^"]*)" fill/)?.[1].match(/m/gi)).toHaveLength(1);
  });
});

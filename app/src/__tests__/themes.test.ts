// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { ACCENTS, accentVars } from "../app/accent";
import { contrast, toRgb } from "../app/color";
import { COLOR_THEMES, applyTheme, isDarkSetting, themeVars } from "../app/themes";

const root = path.join(__dirname, "..", "..");
const css = readFileSync(path.join(root, "src", "index.css"), "utf8");
const block = (dark: boolean) => (dark ? css.slice(css.indexOf("body.dark,")) : css.slice(css.indexOf(":root")));
const status = (name: string, dark: boolean) => block(dark).match(new RegExp(`--${name}:\\s*(#[0-9a-fA-F]{6})`))![1];
const ratio = (a: string, b: string) => contrast(toRgb(a), toRgb(b));

afterEach(() => {
  document.body.removeAttribute("style");
  document.body.className = "";
});

describe.each(COLOR_THEMES)("the $id theme", (theme) => {
  const vars = themeVars(theme);
  const surfaces = [theme.canvas, theme.base, theme.raised];

  it("keeps text and status colours readable on every surface", () => {
    for (const surface of surfaces) {
      expect(ratio(vars["--text-primary"], surface)).toBeGreaterThanOrEqual(7);
      expect(ratio(vars["--text-secondary"], surface)).toBeGreaterThanOrEqual(4.5);
      expect(ratio(vars["--text-tertiary"], surface)).toBeGreaterThanOrEqual(4.5);
      for (const name of ["ok", "warn", "danger"]) {
        expect(ratio(vars[`--${name}`] ?? status(name, theme.dark), surface), `${name} on ${surface}`).toBeGreaterThanOrEqual(4.5);
      }
    }
  });

  it("keeps labels a visible step quieter than the text beside them", () => {
    for (const surface of surfaces) {
      expect(ratio(vars["--text-secondary"], surface) / ratio(vars["--text-tertiary"], surface)).toBeGreaterThan(1.15);
    }
  });

  it("keeps every accent's text readable on every surface", () => {
    for (const { id } of ACCENTS) {
      const ink = accentVars(id, theme.dark, theme.raised)["--accent-ink"];
      for (const surface of surfaces) expect(ratio(ink, surface), id).toBeGreaterThanOrEqual(4.5);
    }
  });
});

it.each([false, true])("keeps the label colour of Light and Dark readable (dark: %s)", (dark) => {
  for (const surface of ["surface-canvas", "surface-base", "surface-raised"]) {
    for (const name of ["text-tertiary", "syn-comment"]) expect(ratio(status(name, dark), status(surface, dark)), `${name} on ${surface}`).toBeGreaterThanOrEqual(4.5);
  }
});

describe("applying a theme", () => {
  it("lays its colours over the page and clears them for Light and Dark", () => {
    expect(applyTheme("midnight", false)).toBe(true);
    expect(document.body.classList.contains("dark")).toBe(true);
    expect(document.body.style.getPropertyValue("--surface-canvas")).toBe("#0b1020");
    expect(applyTheme("light", true)).toBe(false);
    expect(document.body.classList.contains("dark")).toBe(false);
    expect(document.body.getAttribute("style") ?? "").toBe("");
  });

  it("ignores the system's preference", () => {
    expect(isDarkSetting("paper", true)).toBe(false);
    expect(isDarkSetting("ocean", false)).toBe(true);
  });

  it("matches the window colours the Rust side paints first", () => {
    const rust = readFileSync(path.join(root, "src-tauri", "src", "theme.rs"), "utf8");
    const rows = [...rust.matchAll(/\("(\w+)", (true|false), \[0x(\w\w), 0x(\w\w), 0x(\w\w)\]\)/g)];
    expect(rows.map(([, id, dark, r, g, b]) => [id, dark === "true", `#${r}${g}${b}`])).toEqual(
      COLOR_THEMES.map(({ id, dark, canvas }) => [id, dark, canvas]),
    );
  });
});

import { contrast, mix, toHex, toRgb, type Rgb } from "./color";
import type { FixedTheme, ThemeChoice } from "../types";

/** A theme beyond Light and Dark. Everything else it paints with is worked out from these four colours. */
interface ColorTheme {
  id: string;
  label: string;
  dark: boolean;
  canvas: string;
  base: string;
  raised: string;
  text: string;
}

/** `src-tauri/src/theme.rs` holds each canvas too, for the window colour before the page paints. */
export const COLOR_THEMES = [
  { id: "black", label: "themeBlack", dark: true, canvas: "#000000", base: "#0b0b0c", raised: "#19191b", text: "#ededee" },
  { id: "graphite", label: "themeGraphite", dark: true, canvas: "#1c1c1e", base: "#242427", raised: "#303034", text: "#ececee" },
  { id: "midnight", label: "themeMidnight", dark: true, canvas: "#0b1020", base: "#121930", raised: "#1d2645", text: "#e3e8f8" },
  { id: "fjord", label: "themeFjord", dark: true, canvas: "#1b232e", base: "#222c39", raised: "#2c3848", text: "#e2e9f1" },
  { id: "ocean", label: "themeOcean", dark: true, canvas: "#04191d", base: "#082328", raised: "#103238", text: "#dcefef" },
  { id: "forest", label: "themeForest", dark: true, canvas: "#0d1711", base: "#142119", raised: "#1e3025", text: "#e1ece2" },
  { id: "plum", label: "themePlum", dark: true, canvas: "#170f1f", base: "#20162b", raised: "#2e213d", text: "#ede4f4" },
  { id: "wine", label: "themeWine", dark: true, canvas: "#1c0c11", base: "#281319", raised: "#391d25", text: "#f5e4e7" },
  { id: "cocoa", label: "themeCocoa", dark: true, canvas: "#1a130e", base: "#241b14", raised: "#33271e", text: "#f1e7dc" },
  { id: "white", label: "themeWhite", dark: false, canvas: "#fafafa", base: "#ffffff", raised: "#ededed", text: "#1c1c1c" },
  { id: "paper", label: "themePaper", dark: false, canvas: "#f8f3e7", base: "#fffcf4", raised: "#ede6d5", text: "#2c2518" },
  { id: "sand", label: "themeSand", dark: false, canvas: "#f3e9dd", base: "#fcf6ee", raised: "#eadccb", text: "#33241a" },
  { id: "mint", label: "themeMint", dark: false, canvas: "#ebf6ef", base: "#fafefb", raised: "#d9ebdf", text: "#14291d" },
  { id: "sky", label: "themeSky", dark: false, canvas: "#e8f2fb", base: "#fafdff", raised: "#d5e6f5", text: "#12263a" },
  { id: "rose", label: "themeRose", dark: false, canvas: "#fceff1", base: "#fffbfb", raised: "#f5dee2", text: "#381a21" },
  { id: "lavender", label: "themeLavender", dark: false, canvas: "#f1eefb", base: "#fdfcff", raised: "#e2dcf4", text: "#241c3b" },
] as const satisfies readonly ColorTheme[];

export type ColorThemeId = (typeof COLOR_THEMES)[number]["id"];

export function colorTheme(id: string | undefined): ColorTheme | undefined {
  return COLOR_THEMES.find((theme) => theme.id === id);
}

/** Whether a theme is dark. An unknown one, as from a newer build, counts as Dark. */
export const isDarkTheme = (theme: FixedTheme): boolean => theme !== "light" && (colorTheme(theme)?.dark ?? true);

/** The theme the app shows. Matching the system, that is the last one chosen for its side. */
export function themeInUse({ theme, lightTheme = "light", darkTheme = "dark" }: ThemeChoice, prefersDark: boolean): FixedTheme {
  if (theme !== "system") return theme;
  if (prefersDark) return isDarkTheme(darkTheme) ? darkTheme : "dark";
  return isDarkTheme(lightTheme) ? "light" : lightTheme;
}

/** The choice after someone picks a theme: remembered for its side, and matching the system goes on. */
export const withTheme = (choice: ThemeChoice, picked: FixedTheme): Partial<ThemeChoice> => ({
  ...(choice.theme === "system" ? {} : { theme: picked }),
  [isDarkTheme(picked) ? "darkTheme" : "lightTheme"]: picked,
});

/** The choice after "Match system" is switched. Off, the look the computer had picked stays. */
export const withSystem = (choice: ThemeChoice, on: boolean, prefersDark: boolean): Partial<ThemeChoice> => {
  const current = themeInUse(choice, prefersDark);
  return on ? { ...withTheme(choice, current), theme: "system" } : { theme: current };
};

const alpha = (color: Rgb, amount: number) => `rgba(${color.join(", ")}, ${amount})`;

/** Text faded toward the page as far as `fade`, stopping early to keep `need` contrast on the raised surface. */
function faded(text: Rgb, page: Rgb, raised: Rgb, fade: number, need: number): Rgb {
  for (let amount = fade; amount > 0; amount -= 0.02) {
    const color = toRgb(toHex(mix(text, page, amount)));
    if (contrast(color, raised) >= need) return color;
  }
  return text;
}

/** Darker than in Light, whose status colours fall short on tinted surfaces. */
const LIGHT_STATUS = { "--ok": "#156435", "--warn": "#755109", "--danger": "#a91a36" };

/** The variables a colour theme lays over the Light or Dark block in index.css. */
export function themeVars(theme: ColorTheme): Record<string, string> {
  const [canvas, raised, text] = [theme.canvas, theme.raised, theme.text].map(toRgb);
  // Labels reach 4.5 as well, so the text above them keeps more, or a light theme would draw both alike.
  const secondary = toHex(faded(text, canvas, raised, 0.36, 5.5));
  const tertiary = toHex(faded(text, canvas, raised, 0.52, 4.5));
  return {
    "--surface-canvas": theme.canvas,
    "--surface-base": theme.base,
    "--surface-raised": theme.raised,
    "--surface-tint": alpha(text, theme.dark ? 0.06 : 0.05),
    "--rule": alpha(text, 0.1),
    "--rule-strong": alpha(text, 0.22),
    "--rule-control": alpha(text, theme.dark ? 0.4 : 0.52),
    "--text-primary": theme.text,
    "--text-secondary": secondary,
    "--text-tertiary": tertiary,
    "--syn-comment": tertiary,
    "--syn-punct": secondary,
    "--series-dim": alpha(text, theme.dark ? 0.16 : 0.14),
    "--bg-base": theme.canvas,
    "--bg-panel": theme.raised,
    "--bg-input": theme.base,
    "--border-light": toHex(mix(raised, text, theme.dark ? 0.12 : 0.3)),
    "--border-dark": toHex(mix(raised, text, theme.dark ? 0.26 : 0.9)),
    "--text-main": theme.text,
    "--text-muted": secondary,
    "--hover-bg": toHex(mix(raised, text, 0.08)),
    ...(theme.dark ? {} : LIGHT_STATUS),
  };
}

const OVERLAID = [...new Set(COLOR_THEMES.flatMap((theme) => Object.keys(themeVars(theme))))];

/** Paints the page in a theme and returns whether it is dark. */
export function applyTheme(shown: FixedTheme): boolean {
  const dark = isDarkTheme(shown);
  const theme = colorTheme(shown);
  const vars = theme ? themeVars(theme) : {};
  document.body.classList.toggle("dark", dark);
  paintVars(vars);
  return dark;
}

/** Sets a theme's variables and drops the ones an earlier theme left behind. */
export function paintVars(vars: Record<string, string>): void {
  const { style } = document.body;
  for (const name of OVERLAID) {
    if (vars[name]) style.setProperty(name, vars[name]);
    else style.removeProperty(name);
  }
}

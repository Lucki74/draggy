import CONTROLS from "./widgetLook.css?raw";

/** The look a page drawn in the chat starts with: the chat's own colours, type and controls. Whatever the page sets
 * itself wins. The prompt names these variables, so a widget can use them too. */

/** What a page may use, and which of the app's colours it is. */
const COLOURS = {
  canvas: "--surface-canvas",
  surface: "--surface-base",
  raised: "--surface-raised",
  text: "--text-primary",
  muted: "--text-secondary",
  line: "--rule",
  "line-strong": "--rule-strong",
  control: "--rule-control",
  accent: "--accent",
  "accent-text": "--accent-text",
  "accent-ink": "--accent-ink",
  focus: "--focus",
  ok: "--ok",
  warn: "--warn",
  danger: "--danger",
  "series-1": "--series-1",
  "series-2": "--series-2",
  "series-3": "--series-3",
  "series-4": "--series-4",
  "series-5": "--series-5",
  radius: "--r-sm",
  "radius-large": "--r-md",
} as const;

type Name = keyof typeof COLOURS;

export interface WidgetLook {
  dark: boolean;
  css: string;
  /** What a page with a background of its own gets on top: room around its content, and round corners. */
  card: string;
}

const PAPER = { dark: false, canvas: "#ffffff", text: "#1a1e24" };
const NIGHT = { dark: true, canvas: "#15171a", text: "#e7eaed" };

/** With a background of its own on <html>, a page's <body> would colour only as far as its text goes. */
const BARE = ":where(html){background:none}";
const CARD = ":where(html){clip-path:inset(0 round var(--radius-large))}:where(body){padding:1rem}";

/** The app's look first, then the opposite one, for a page that cannot be read in the first. */
export function widgetLooks(): WidgetLook[] {
  const isDark = document.body.classList.contains("dark");
  const style = getComputedStyle(document.body);
  const own = (name: Name) => style.getPropertyValue(COLOURS[name]).trim();
  // What 1rem is in the app, so the page follows the text size of the settings.
  const rem = getComputedStyle(document.documentElement).fontSize || "1rem";

  const css = (dark: boolean, value: (name: Name) => string) => {
    const variables = (Object.keys(COLOURS) as Name[]).map((name) => [name, value(name)]).filter(([, set]) => set);
    return `:where(:root){color-scheme:${dark ? "dark" : "light"};--rem:${rem};--font:Draggy,system-ui,sans-serif;--mono:ui-monospace,SFMono-Regular,Menlo,monospace;${variables.map(([name, set]) => `--${name}:${set}`).join(";")}}
${CONTROLS}`;
  };

  const [app, other] = isDark ? [NIGHT, PAPER] : [PAPER, NIGHT];
  const mixed = (part: number) => `color-mix(in srgb,${other.text} ${part}%,${other.canvas})`;
  const opposite: Partial<Record<Name, string>> = {
    canvas: other.canvas,
    surface: other.canvas,
    raised: mixed(7),
    text: other.text,
    muted: mixed(70),
    line: mixed(12),
    "line-strong": mixed(24),
    control: mixed(50),
    "accent-ink": other.text,
  };
  return [
    { dark: isDark, css: css(isDark, (name) => own(name) || (name === "canvas" || name === "text" ? app[name] : "")), card: CARD + BARE },
    { dark: other.dark, css: `${css(other.dark, (name) => opposite[name] ?? own(name))}\n${CARD}`, card: BARE },
  ];
}

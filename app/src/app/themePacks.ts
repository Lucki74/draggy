import { contrast, toRgb } from "./color";
import { colorTheme, themeVars } from "./themes";
import { THEME_PALETTES } from "../onboarding/palettes";
import type { AppSettings } from "../types";

export const THEME_PACK_FORMAT = "draggy-theme-pack";
export const THEME_PACK_VERSION = 1;
export const MAX_THEME_PACK_BYTES = 512 * 1024;
export const MAX_WALLPAPER_DATA_URL_BYTES = 450 * 1024;
export const MIN_TEXT_CONTRAST = 4.5;

const STORAGE_KEY = "theme_packs_v1";
const ACTIVE_KEY = "active_theme_pack_v1";
const HEX_COLOR_RE = /^#(?:[0-9a-f]{3}|[0-9a-f]{6})$/i;
const RGB_COLOR_RE = /^rgb\(\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})\s*\)$/i;
const HSL_COLOR_RE = /^hsl\(\s*(\d{1,3})\s*,\s*(\d{1,3})%\s*,\s*(\d{1,3})%\s*\)$/i;
const FONT_FAMILY_RE = /^[A-Za-z0-9 _,'"-]{1,120}$/;
const WALLPAPER_PRESET_RE = /^preset:[a-z0-9][a-z0-9-]{0,47}$/;
const WALLPAPER_DATA_RE = /^data:image\/(?:png|jpeg|webp);base64,[A-Za-z0-9+/=]+$/;

export interface ThemePackColors {
  canvas: string;
  base: string;
  raised: string;
  text: string;
  accent?: string;
}

export interface ThemePack {
  format: typeof THEME_PACK_FORMAT;
  version: typeof THEME_PACK_VERSION;
  id: string;
  name: string;
  author?: string;
  mode: "light" | "dark";
  colors: ThemePackColors;
  fontFamily?: string;
  wallpaper?: string;
}

export interface ThemePackWarning {
  kind: "low-contrast-canvas" | "low-contrast-raised";
  ratio: number;
}

export type ThemePackParseResult =
  | { ok: true; pack: ThemePack; warnings: ThemePackWarning[] }
  | { ok: false; error: string };

const utf8Bytes = (text: string): number =>
  typeof TextEncoder !== "undefined" ? new TextEncoder().encode(text).length : text.length;

function slugify(name: string): string {
  const base = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return base || "custom-theme";
}

export function isSafeColor(value: unknown): value is string {
  if (typeof value !== "string") return false;
  const trimmed = value.trim();
  if (HEX_COLOR_RE.test(trimmed)) return true;
  const rgb = RGB_COLOR_RE.exec(trimmed);
  if (rgb) return [rgb[1], rgb[2], rgb[3]].every((part) => Number(part) <= 255);
  const hsl = HSL_COLOR_RE.exec(trimmed);
  if (hsl) return Number(hsl[1]) <= 360 && Number(hsl[2]) <= 100 && Number(hsl[3]) <= 100;
  return false;
}

function colorToHex(value: string): string | null {
  const trimmed = value.trim();
  if (HEX_COLOR_RE.test(trimmed)) {
    if (trimmed.length === 4) {
      const [, r, g, b] = trimmed;
      return `#${r}${r}${g}${g}${b}${b}`.toLowerCase();
    }
    return trimmed.toLowerCase();
  }
  const rgb = RGB_COLOR_RE.exec(trimmed);
  if (rgb) {
    const parts = [rgb[1], rgb[2], rgb[3]].map((part) => Number(part).toString(16).padStart(2, "0"));
    return `#${parts.join("")}`;
  }
  const hsl = HSL_COLOR_RE.exec(trimmed);
  if (hsl) {
    const h = Number(hsl[1]) / 360;
    const s = Number(hsl[2]) / 100;
    const l = Number(hsl[3]) / 100;
    const q = l < 0.5 ? l * (1 + s) : l + s - l * s;
    const p = 2 * l - q;
    const channel = (t: number) => {
      let x = t;
      if (x < 0) x += 1;
      if (x > 1) x -= 1;
      if (x < 1 / 6) return p + (q - p) * 6 * x;
      if (x < 1 / 2) return q;
      if (x < 2 / 3) return p + (q - p) * (2 / 3 - x) * 6;
      return p;
    };
    const [r, g, b] = s === 0 ? [l, l, l] : [channel(h + 1 / 3), channel(h), channel(h - 1 / 3)];
    return `#${[r, g, b].map((v) => Math.round(v * 255).toString(16).padStart(2, "0")).join("")}`;
  }
  return null;
}

export function sanitizeFontFamily(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (!trimmed || !FONT_FAMILY_RE.test(trimmed)) return null;
  return trimmed;
}

export function isSafeWallpaper(value: unknown): value is string {
  if (typeof value !== "string") return false;
  const trimmed = value.trim();
  if (WALLPAPER_PRESET_RE.test(trimmed)) return true;
  if (!WALLPAPER_DATA_RE.test(trimmed)) return false;
  return utf8Bytes(trimmed) <= MAX_WALLPAPER_DATA_URL_BYTES;
}

export function themePackWarnings(pack: Pick<ThemePack, "colors">): ThemePackWarning[] {
  const warnings: ThemePackWarning[] = [];
  const textHex = colorToHex(pack.colors.text);
  const canvasHex = colorToHex(pack.colors.canvas);
  const raisedHex = colorToHex(pack.colors.raised);
  if (!textHex || !canvasHex || !raisedHex) return warnings;

  const textRgb = toRgb(textHex);
  const onCanvas = contrast(textRgb, toRgb(canvasHex));
  if (onCanvas < MIN_TEXT_CONTRAST) {
    warnings.push({ kind: "low-contrast-canvas", ratio: Math.round(onCanvas * 100) / 100 });
  }
  const onRaised = contrast(textRgb, toRgb(raisedHex));
  if (onRaised < MIN_TEXT_CONTRAST) {
    warnings.push({ kind: "low-contrast-raised", ratio: Math.round(onRaised * 100) / 100 });
  }
  return warnings;
}

export function parseThemePack(raw: string): ThemePackParseResult {
  if (utf8Bytes(raw) > MAX_THEME_PACK_BYTES) {
    return { ok: false, error: "Theme pack exceeds the maximum size." };
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return { ok: false, error: "Theme pack is not valid JSON." };
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    return { ok: false, error: "Theme pack must be a JSON object." };
  }
  const record = parsed as Record<string, unknown>;
  if (record.format !== THEME_PACK_FORMAT) {
    return { ok: false, error: "Unsupported theme pack format." };
  }
  if (record.version !== THEME_PACK_VERSION) {
    return { ok: false, error: "Unsupported theme pack version." };
  }
  if (typeof record.name !== "string" || !record.name.trim() || record.name.trim().length > 80) {
    return { ok: false, error: "Theme pack needs a name (1-80 characters)." };
  }
  if (record.mode !== "light" && record.mode !== "dark") {
    return { ok: false, error: "Theme pack mode must be light or dark." };
  }
  if (!record.colors || typeof record.colors !== "object" || Array.isArray(record.colors)) {
    return { ok: false, error: "Theme pack colors must be an object." };
  }
  const colorsRaw = record.colors as Record<string, unknown>;
  for (const key of ["canvas", "base", "raised", "text"] as const) {
    if (!isSafeColor(colorsRaw[key])) {
      return { ok: false, error: `Invalid color for ${key}.` };
    }
  }
  if (colorsRaw.accent !== undefined && !isSafeColor(colorsRaw.accent)) {
    return { ok: false, error: "Invalid color for accent." };
  }

  let fontFamily: string | undefined;
  if (record.fontFamily !== undefined) {
    const clean = sanitizeFontFamily(record.fontFamily);
    if (!clean) return { ok: false, error: "Invalid font family." };
    fontFamily = clean;
  }

  let wallpaper: string | undefined;
  if (record.wallpaper !== undefined) {
    if (!isSafeWallpaper(record.wallpaper)) {
      return { ok: false, error: "Invalid or disallowed wallpaper value." };
    }
    wallpaper = record.wallpaper.trim();
  }

  const name = record.name.trim();
  const id = typeof record.id === "string" && record.id.trim() ? slugify(record.id) : slugify(name);
  const author =
    typeof record.author === "string" && record.author.trim()
      ? record.author.trim().slice(0, 80)
      : undefined;

  const pack: ThemePack = {
    format: THEME_PACK_FORMAT,
    version: THEME_PACK_VERSION,
    id,
    name,
    ...(author ? { author } : {}),
    mode: record.mode,
    colors: {
      canvas: (colorsRaw.canvas as string).trim(),
      base: (colorsRaw.base as string).trim(),
      raised: (colorsRaw.raised as string).trim(),
      text: (colorsRaw.text as string).trim(),
      ...(colorsRaw.accent !== undefined ? { accent: (colorsRaw.accent as string).trim() } : {}),
    },
    ...(fontFamily ? { fontFamily } : {}),
    ...(wallpaper ? { wallpaper } : {}),
  };

  return { ok: true, pack, warnings: themePackWarnings(pack) };
}

/** Builds a shareable theme pack JSON string from the active app settings. */
export function exportCurrentThemePack(settings: AppSettings, name = "My Draggy Theme"): string {
  const custom = colorTheme(settings.theme);
  const mode: "light" | "dark" = custom ? (custom.dark ? "dark" : "light") : settings.theme === "light" ? "light" : "dark";
  const palette = THEME_PALETTES[mode];
  const pack: ThemePack = {
    format: THEME_PACK_FORMAT,
    version: THEME_PACK_VERSION,
    id: slugify(name),
    name: name.trim() || "My Draggy Theme",
    mode,
    colors: {
      canvas: custom?.canvas ?? palette.canvas,
      base: custom?.base ?? palette.canvas,
      raised: custom?.raised ?? palette.raised,
      text: custom?.text ?? palette.primary,
    },
  };
  return JSON.stringify(pack, null, 2);
}

export function readThemePacks(): ThemePack[] {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const valid: ThemePack[] = [];
    for (const item of parsed) {
      const checked = parseThemePack(JSON.stringify(item));
      if (checked.ok) valid.push(checked.pack);
    }
    return valid;
  } catch {
    return [];
  }
}

export function saveThemePack(pack: ThemePack): ThemePack[] {
  const existing = readThemePacks().filter((one) => one.id !== pack.id);
  const next = [pack, ...existing];
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    // Storage may be unavailable or full.
  }
  return next;
}

export function readActiveThemePackId(): string | null {
  try {
    const id = localStorage.getItem(ACTIVE_KEY)?.trim();
    return id || null;
  } catch {
    return null;
  }
}

export function setActiveThemePackId(id: string | null): void {
  try {
    if (id) localStorage.setItem(ACTIVE_KEY, id);
    else localStorage.removeItem(ACTIVE_KEY);
  } catch {
    // Storage may be unavailable.
  }
}

export function removeThemePack(id: string): ThemePack[] {
  const next = readThemePacks().filter((one) => one.id !== id);
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    // Storage may be unavailable.
  }
  if (readActiveThemePackId() === id) {
    clearActiveThemePack();
  }
  return next;
}

const PACK_STYLE_KEYS = ["--accent", "--font-sans", "--theme-wallpaper"] as const;

export function applyThemePack(pack: ThemePack): void {
  const canvasHex = colorToHex(pack.colors.canvas);
  const baseHex = colorToHex(pack.colors.base);
  const raisedHex = colorToHex(pack.colors.raised);
  const textHex = colorToHex(pack.colors.text);
  if (!canvasHex || !baseHex || !raisedHex || !textHex) return;

  const { classList, style } = document.body;
  classList.toggle("dark", pack.mode === "dark");
  const vars = themeVars({
    id: pack.id,
    label: pack.name,
    dark: pack.mode === "dark",
    canvas: canvasHex,
    base: baseHex,
    raised: raisedHex,
    text: textHex,
  });
  for (const [name, value] of Object.entries(vars)) {
    style.setProperty(name, value);
  }
  if (pack.colors.accent && isSafeColor(pack.colors.accent)) {
    style.setProperty("--accent", pack.colors.accent.trim());
  } else {
    style.removeProperty("--accent");
  }
  const safeFont = sanitizeFontFamily(pack.fontFamily);
  if (safeFont) style.setProperty("--font-sans", safeFont);
  else style.removeProperty("--font-sans");
  if (pack.wallpaper && isSafeWallpaper(pack.wallpaper) && WALLPAPER_DATA_RE.test(pack.wallpaper.trim())) {
    style.setProperty("--theme-wallpaper", `url("${pack.wallpaper.trim()}")`);
  } else {
    style.removeProperty("--theme-wallpaper");
  }
}

export function clearThemePackOverrides(): void {
  const { style } = document.body;
  for (const key of PACK_STYLE_KEYS) style.removeProperty(key);
}

export function clearActiveThemePack(): void {
  setActiveThemePackId(null);
  clearThemePackOverrides();
}

/** Re-applies the persisted active theme pack on startup or after theme resets. */
export function reapplyActiveThemePack(): ThemePack | null {
  const activeId = readActiveThemePackId();
  if (!activeId) return null;
  const pack = readThemePacks().find((one) => one.id === activeId);
  if (!pack) {
    clearActiveThemePack();
    return null;
  }
  applyThemePack(pack);
  return pack;
}

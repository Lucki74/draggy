import { accentColor, applyAccent } from "./accent";
import { contrast, toRgb } from "./color";
import { applyTheme, colorTheme, isDarkTheme, paintVars, themeInUse, themeVars } from "./themes";
import { THEME_PALETTES } from "../onboarding/palettes";
import type { AppSettings, ThemeChoice } from "../types";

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

/** Why a pack was refused, as a translation key. `field` names the value that failed. */
export interface ThemePackError {
  key: "themePackTooLarge" | "themePackNotPack" | "themePackWrongVersion" | "themePackBadField";
  field?: string;
}

export type ThemePackParseResult =
  | { ok: true; pack: ThemePack; warnings: ThemePackWarning[] }
  | { ok: false; error: ThemePackError };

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
    const hue = Number(hsl[1]) / 360;
    const saturation = Number(hsl[2]) / 100;
    const lightness = Number(hsl[3]) / 100;
    const high = lightness < 0.5 ? lightness * (1 + saturation) : lightness + saturation - lightness * saturation;
    const low = 2 * lightness - high;
    const channel = (turn: number) => {
      const wrapped = (turn + 1) % 1;
      if (wrapped < 1 / 6) return low + (high - low) * 6 * wrapped;
      if (wrapped < 1 / 2) return high;
      if (wrapped < 2 / 3) return low + (high - low) * (2 / 3 - wrapped) * 6;
      return low;
    };
    const shares = saturation === 0 ? [lightness, lightness, lightness] : [channel(hue + 1 / 3), channel(hue), channel(hue - 1 / 3)];
    return `#${shares.map((share) => Math.round(share * 255).toString(16).padStart(2, "0")).join("")}`;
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

const refused = (key: ThemePackError["key"], field?: string): ThemePackParseResult => ({
  ok: false,
  error: field ? { key, field } : { key },
});

export function parseThemePack(raw: string): ThemePackParseResult {
  if (utf8Bytes(raw) > MAX_THEME_PACK_BYTES) return refused("themePackTooLarge");
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return refused("themePackNotPack");
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return refused("themePackNotPack");
  const record = parsed as Record<string, unknown>;
  if (record.format !== THEME_PACK_FORMAT) return refused("themePackNotPack");
  if (record.version !== THEME_PACK_VERSION) return refused("themePackWrongVersion");
  if (typeof record.name !== "string" || !record.name.trim() || record.name.trim().length > 80) {
    return refused("themePackBadField", "name");
  }
  if (record.mode !== "light" && record.mode !== "dark") return refused("themePackBadField", "mode");
  if (!record.colors || typeof record.colors !== "object" || Array.isArray(record.colors)) {
    return refused("themePackBadField", "colors");
  }
  const colorsRaw = record.colors as Record<string, unknown>;
  for (const key of ["canvas", "base", "raised", "text"] as const) {
    if (!isSafeColor(colorsRaw[key])) return refused("themePackBadField", `colors.${key}`);
  }
  if (colorsRaw.accent !== undefined && !isSafeColor(colorsRaw.accent)) {
    return refused("themePackBadField", "colors.accent");
  }

  let fontFamily: string | undefined;
  if (record.fontFamily !== undefined) {
    const clean = sanitizeFontFamily(record.fontFamily);
    if (!clean) return refused("themePackBadField", "fontFamily");
    fontFamily = clean;
  }

  let wallpaper: string | undefined;
  if (record.wallpaper !== undefined) {
    if (!isSafeWallpaper(record.wallpaper)) return refused("themePackBadField", "wallpaper");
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

/** The pack in use as JSON, or one made from the chosen theme and accent when none is. */
export function exportCurrentThemePack(settings: AppSettings, name = "My Draggy Theme", prefersDark = true): string {
  const active = activeThemePack();
  if (active) return JSON.stringify(active, null, 2);
  const shown = themeInUse(settings, prefersDark);
  const custom = colorTheme(shown);
  const mode = isDarkTheme(shown) ? "dark" : "light";
  const palette = THEME_PALETTES[mode];
  const pack: ThemePack = {
    format: THEME_PACK_FORMAT,
    version: THEME_PACK_VERSION,
    id: slugify(name),
    name: name.trim() || "My Draggy Theme",
    mode,
    colors: {
      canvas: custom?.canvas ?? palette.canvas,
      base: custom?.base ?? palette.base,
      raised: custom?.raised ?? palette.raised,
      text: custom?.text ?? palette.primary,
      accent: accentColor(settings.accent),
    },
  };
  return JSON.stringify(pack, null, 2);
}

export interface ThemePackBackup {
  packs: ThemePack[];
  activeId: string | null;
}

/** Captures installed theme packs and the active pack id so sqlite settings backups preserve them. */
export function exportThemePacksBackup(): ThemePackBackup {
  return {
    packs: readThemePacks(),
    activeId: readActiveThemePackId(),
  };
}

/** Restores validated theme packs from a backup blob, skipping malformed entries without throwing. */
export function restoreThemePacksBackup(raw: unknown): ThemePackBackup | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const record = raw as Record<string, unknown>;
  if (!Array.isArray(record.packs)) return null;
  const packs: ThemePack[] = [];
  for (const item of record.packs) {
    try {
      const checked = parseThemePack(JSON.stringify(item));
      if (checked.ok) packs.push(checked.pack);
    } catch {
      // silent-ok: malformed backup entry is skipped during restore.
    }
  }
  const activeRaw = typeof record.activeId === "string" ? record.activeId.trim() : "";
  const activeId = activeRaw && packs.some((one) => one.id === activeRaw) ? activeRaw : null;
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(packs));
    if (activeId) localStorage.setItem(ACTIVE_KEY, activeId);
    else localStorage.removeItem(ACTIVE_KEY);
  } catch {
    return null;
  }
  return { packs, activeId };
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

/** Adds or replaces a pack. Returns null when the browser storage will not take it. */
export function saveThemePack(pack: ThemePack): ThemePack[] | null {
  const existing = readThemePacks().filter((one) => one.id !== pack.id);
  const next = [pack, ...existing];
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    return null;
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
    // silent-ok: with no storage there is nothing to remember and the page still paints.
  }
}

export function removeThemePack(id: string): ThemePack[] {
  const next = readThemePacks().filter((one) => one.id !== id);
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    // silent-ok: with no storage there is nothing to remember and the page still paints.
  }
  if (readActiveThemePackId() === id) {
    clearActiveThemePack();
  }
  return next;
}

const PACK_STYLE_KEYS = ["--font-sans", "--theme-wallpaper"] as const;
/** Used when a pack's own font is not installed, so the text does not drop to the browser's serif. */
const FONT_FALLBACK = "system-ui, sans-serif";

/** Lays a pack over the page. A pack with no accent of its own keeps the chosen one. */
export function applyThemePack(pack: ThemePack, accent?: string): void {
  const canvas = colorToHex(pack.colors.canvas);
  const base = colorToHex(pack.colors.base);
  const raised = colorToHex(pack.colors.raised);
  const text = colorToHex(pack.colors.text);
  if (!canvas || !base || !raised || !text) return;

  const dark = pack.mode === "dark";
  const { classList, style } = document.body;
  classList.toggle("dark", dark);
  paintVars(themeVars({ id: pack.id, label: pack.name, dark, canvas, base, raised, text }));
  const own = isSafeColor(pack.colors.accent) ? colorToHex(pack.colors.accent) : null;
  applyAccent(own ?? accent, dark, raised);

  const font = sanitizeFontFamily(pack.fontFamily);
  if (font) style.setProperty("--font-sans", `${font}, ${FONT_FALLBACK}`);
  else style.removeProperty("--font-sans");

  const picture = pack.wallpaper?.trim();
  const drawn = picture && isSafeWallpaper(picture) ? picture : null;
  if (drawn) style.setProperty("--theme-wallpaper", `url("${drawn}")`);
  else style.removeProperty("--theme-wallpaper");
  classList.toggle("has-wallpaper", drawn !== null);
}

/** Removes what only a pack sets. The colours are repainted by `paintAppearance`. */
export function clearThemePackOverrides(): void {
  const { classList, style } = document.body;
  classList.remove("has-wallpaper");
  for (const key of PACK_STYLE_KEYS) style.removeProperty(key);
}

export function clearActiveThemePack(): void {
  setActiveThemePackId(null);
  clearThemePackOverrides();
}

function activeThemePack(): ThemePack | null {
  const activeId = readActiveThemePackId();
  if (!activeId) return null;
  return readThemePacks().find((one) => one.id === activeId) ?? null;
}

/** Re-applies the persisted active theme pack, forgetting one that is gone. */
export function reapplyActiveThemePack(accent?: string): ThemePack | null {
  const pack = activeThemePack();
  if (pack) applyThemePack(pack, accent);
  else if (readActiveThemePackId()) clearActiveThemePack();
  return pack;
}

/** Paints the chosen theme and accent, then the active pack over them. */
export function paintAppearance(
  choice: ThemeChoice,
  accent: string | undefined,
  prefersDark = window.matchMedia?.("(prefers-color-scheme: dark)").matches ?? true,
): void {
  const theme = themeInUse(choice, prefersDark);
  applyAccent(accent, applyTheme(theme), colorTheme(theme)?.raised);
  reapplyActiveThemePack(accent);
}

// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import {
  MAX_THEME_PACK_BYTES,
  THEME_PACK_FORMAT,
  THEME_PACK_VERSION,
  applyThemePack,
  clearActiveThemePack,
  exportCurrentThemePack,
  exportThemePacksBackup,
  isSafeColor,
  isSafeWallpaper,
  paintAppearance,
  parseThemePack,
  readActiveThemePackId,
  readThemePacks,
  reapplyActiveThemePack,
  removeThemePack,
  restoreThemePacksBackup,
  sanitizeFontFamily,
  saveThemePack,
  setActiveThemePackId,
  type ThemePack,
} from "../app/themePacks";
import type { AppSettings } from "../types";

const VALID_PACK: ThemePack = {
  format: THEME_PACK_FORMAT,
  version: THEME_PACK_VERSION,
  id: "ocean-breeze",
  name: "Ocean Breeze",
  author: "Demo",
  mode: "dark",
  colors: {
    canvas: "#0a192f",
    base: "#112240",
    raised: "#1d3557",
    text: "#e6f1ff",
    accent: "rgb(100, 255, 218)",
  },
  fontFamily: "Inter, system-ui, sans-serif",
  wallpaper: "data:image/png;base64,iVBORw0KGgo=",
};

afterEach(() => {
  localStorage.clear();
  clearActiveThemePack();
});

describe("themePacks", () => {
  it("round-trips export and import cleanly", () => {
    const exported = exportCurrentThemePack({ theme: "dark" } as AppSettings, "My Exported Theme");
    const parsed = parseThemePack(exported);
    expect(parsed.ok).toBe(true);
    if (parsed.ok) {
      expect(parsed.pack.format).toBe(THEME_PACK_FORMAT);
      expect(parsed.pack.version).toBe(THEME_PACK_VERSION);
      expect(parsed.pack.name).toBe("My Exported Theme");
      expect(parsed.warnings).toEqual([]);
    }
  });

  it("validates safe color formats and rejects CSS injection", () => {
    expect(isSafeColor("#fff")).toBe(true);
    expect(isSafeColor("#0a192f")).toBe(true);
    expect(isSafeColor("rgb(10, 20, 30)")).toBe(true);
    expect(isSafeColor("hsl(210, 50%, 40%)")).toBe(true);

    expect(isSafeColor("red; background: url(https://evil.test)")).toBe(false);
    expect(isSafeColor("expression(alert(1))")).toBe(false);
    expect(isSafeColor("var(--other)")).toBe(false);
    expect(isSafeColor("rgb(300, 0, 0)")).toBe(false);
  });

  it("sanitizes fontFamily and rejects injection characters", () => {
    expect(sanitizeFontFamily("Inter, 'Segoe UI', sans-serif")).toBe("Inter, 'Segoe UI', sans-serif");
    expect(sanitizeFontFamily("Inter; } body { display: none")).toBeNull();
    expect(sanitizeFontFamily("url(https://evil.test/f.woff2)")).toBeNull();
  });

  it("rejects external, javascript and SVG wallpapers while allowing safe data images", () => {
    expect(isSafeWallpaper("preset:subtle-grid")).toBe(false);
    expect(isSafeWallpaper("data:image/png;base64,iVBORw0KGgo=")).toBe(true);
    expect(isSafeWallpaper("data:image/webp;base64,UklGRg==")).toBe(true);

    expect(isSafeWallpaper("https://evil.test/bg.png")).toBe(false);
    expect(isSafeWallpaper("http://127.0.0.1/bg.png")).toBe(false);
    expect(isSafeWallpaper("javascript:alert(1)")).toBe(false);
    expect(isSafeWallpaper("data:image/svg+xml;base64,PHN2Zz4=")).toBe(false);
  });

  it("enforces schema version and byte size cap", () => {
    expect(parseThemePack(JSON.stringify({ ...VALID_PACK, version: 99 })).ok).toBe(false);
    expect(parseThemePack(JSON.stringify({ ...VALID_PACK, format: "other" })).ok).toBe(false);
    const oversized = JSON.stringify({ ...VALID_PACK, name: "a".repeat(MAX_THEME_PACK_BYTES) });
    expect(parseThemePack(oversized).ok).toBe(false);
  });

  it("emits WCAG contrast warnings for low-contrast colors", () => {
    const low = parseThemePack(
      JSON.stringify({
        ...VALID_PACK,
        colors: { canvas: "#222222", base: "#222222", raised: "#2a2a2a", text: "#333333" },
      }),
    );
    expect(low.ok).toBe(true);
    if (low.ok) {
      expect(low.warnings.length).toBeGreaterThan(0);
      expect(low.warnings[0].ratio).toBeLessThan(4.5);
    }
  });

  it("persists, removes and recovers from corrupt localStorage", () => {
    localStorage.setItem("theme_packs_v1", "{not-json");
    expect(readThemePacks()).toEqual([]);

    const saved = saveThemePack(VALID_PACK);
    expect(saved).toHaveLength(1);
    expect(readThemePacks()[0].id).toBe("ocean-breeze");

    const after = removeThemePack("ocean-breeze");
    expect(after).toEqual([]);
    expect(readThemePacks()).toEqual([]);
  });

  it("persists active pack, reapplies on startup, and clears overrides on removal or reset", () => {
    saveThemePack(VALID_PACK);
    setActiveThemePackId(VALID_PACK.id);
    expect(readActiveThemePackId()).toBe(VALID_PACK.id);

    const applied = reapplyActiveThemePack();
    expect(applied?.id).toBe(VALID_PACK.id);
    expect(document.body.classList.contains("dark")).toBe(true);
    expect(document.body.style.getPropertyValue("--accent")).toBe("#64ffda");
    expect(document.body.style.getPropertyValue("--font-sans")).toBe(`${VALID_PACK.fontFamily}, system-ui, sans-serif`);
    expect(document.body.classList.contains("has-wallpaper")).toBe(true);

    // Removing the active pack clears persisted id and override CSS variables.
    removeThemePack(VALID_PACK.id);
    expect(readActiveThemePackId()).toBeNull();
    expect(document.body.classList.contains("has-wallpaper")).toBe(false);
    paintAppearance({ theme: "dark" }, "blue", true);
    expect(document.body.style.getPropertyValue("--accent")).toBe("#0072b2");
    expect(document.body.style.getPropertyValue("--surface-canvas")).toBe("");
    expect(document.body.style.getPropertyValue("--font-sans")).toBe("");

    // Missing active pack id clears itself safely.
    setActiveThemePackId("does-not-exist");
    expect(reapplyActiveThemePack()).toBeNull();
    expect(readActiveThemePackId()).toBeNull();
  });

  it("rejects unsafe accent, fontFamily and wallpaper passed directly to applyThemePack", () => {
    applyThemePack({
      ...VALID_PACK,
      colors: { ...VALID_PACK.colors, accent: "red; background: url(https://evil.test)" },
      fontFamily: "Inter; } body { display: none",
      wallpaper: "https://evil.test/bg.png",
    });
    // The pack's accent is refused, so the default one stays.
    expect(document.body.style.getPropertyValue("--accent")).toBe("#d55e00");
    expect(document.body.style.getPropertyValue("--font-sans")).toBe("");
    expect(document.body.style.getPropertyValue("--theme-wallpaper")).toBe("");
  });

  it("keeps the chosen accent under a pack that brings none", () => {
    const { accent: _accent, ...colors } = VALID_PACK.colors;
    saveThemePack({ ...VALID_PACK, colors });
    setActiveThemePackId(VALID_PACK.id);
    paintAppearance({ theme: "light" }, "blue", false);
    expect(document.body.classList.contains("dark")).toBe(true);
    expect(document.body.style.getPropertyValue("--surface-canvas")).toBe("#0a192f");
    expect(document.body.style.getPropertyValue("--accent")).toBe("#0072b2");
  });

  it("exports the pack in use, or the chosen theme and accent", () => {
    const plain = parseThemePack(exportCurrentThemePack({ theme: "system", accent: "blue" } as AppSettings, "Mine", false));
    expect(plain.ok && plain.pack.mode).toBe("light");
    expect(plain.ok && plain.pack.colors.accent).toBe("#0072B2");

    saveThemePack(VALID_PACK);
    setActiveThemePackId(VALID_PACK.id);
    expect(JSON.parse(exportCurrentThemePack({ theme: "light" } as AppSettings))).toEqual(VALID_PACK);
  });

  it("names the value that made a pack unreadable", () => {
    expect(parseThemePack("{")).toEqual({ ok: false, error: { key: "themePackNotPack" } });
    expect(parseThemePack(JSON.stringify({ ...VALID_PACK, wallpaper: "preset:grid" }))).toEqual({
      ok: false,
      error: { key: "themePackBadField", field: "wallpaper" },
    });
  });

  it("round-trips theme packs and active id through backup", () => {
    saveThemePack(VALID_PACK);
    setActiveThemePackId(VALID_PACK.id);
    const snapshot = exportThemePacksBackup();
    expect(snapshot).toEqual({ packs: [VALID_PACK], activeId: VALID_PACK.id });

    localStorage.clear();
    expect(readThemePacks()).toEqual([]);
    expect(readActiveThemePackId()).toBeNull();

    expect(restoreThemePacksBackup(snapshot)).toEqual(snapshot);
    expect(readThemePacks()).toEqual([VALID_PACK]);
    expect(readActiveThemePackId()).toBe(VALID_PACK.id);
  });

  it("skips malformed entries and clears dangling active id on restore", () => {
    expect(restoreThemePacksBackup(null)).toBeNull();
    expect(restoreThemePacksBackup({ packs: "nope", activeId: null })).toBeNull();

    const restored = restoreThemePacksBackup({
      packs: [{ bad: true }, VALID_PACK, { ...VALID_PACK, wallpaper: "preset:grid" }],
      activeId: "missing-id",
    });
    expect(restored).toEqual({ packs: [VALID_PACK], activeId: null });
    expect(readThemePacks()).toEqual([VALID_PACK]);
    expect(readActiveThemePackId()).toBeNull();
  });
});

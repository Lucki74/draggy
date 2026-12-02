// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { act, renderHook } from "@testing-library/react";
import { loadSettings, useSettings } from "../app/settings";
import { SETTINGS_KEY } from "../storage";

afterEach(() => {
  localStorage.clear();
  document.documentElement.style.fontSize = "";
});

function loadSaved(saved: Record<string, unknown>) {
  localStorage.setItem(SETTINGS_KEY, JSON.stringify(saved));
  return loadSettings().textSize;
}

describe("text size", () => {
  it("starts at 13 px and maps Small, Medium and Large to 11, 13 and 16", () => {
    expect(loadSettings().textSize).toBe(13);
    expect(loadSaved({ fontSize: "sm" })).toBe(11);
    expect(loadSaved({ fontSize: "base" })).toBe(13);
    expect(loadSaved({ fontSize: "lg" })).toBe(16);
    expect(loadSaved({ fontSize: "lg", textSize: 9 })).toBe(9);
  });

  it("sets the root font size, 16 px at the default", () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ textSize: 13 }));
    const { result } = renderHook(() => useSettings(true));
    expect(document.documentElement.style.fontSize).toBe("16px");

    act(() => result.current[1]((prev) => ({ ...prev, textSize: 7 })));
    expect(parseFloat(document.documentElement.style.fontSize)).toBeCloseTo((7 * 16) / 13);
    act(() => result.current[1]((prev) => ({ ...prev, textSize: 40 })));
    expect(parseFloat(document.documentElement.style.fontSize)).toBeCloseTo((16 * 16) / 13);
  });
});

/** Fixed pixel text that would not follow the text size: Tailwind classes, CSS, and inline styles. */
const FIXED_TEXT = [
  /\b(?:text|leading)-\[\d+(?:\.\d+)?px\]/g,
  /\b(?:font-size|line-height):\s*\d+(?:\.\d+)?px/g,
  /\bfont:\s*\d+(?:\.\d+)?px/g,
  /\bfontSize\s*[:=]\s*\{?\s*["']?\d+(?:\.\d+)?(?:px)?["']?\s*\}?[\s,;]/g,
  // A bare lineHeight is a multiplier, which follows the text size.
  /\blineHeight\s*[:=]\s*\{?\s*["']\d+(?:\.\d+)?px["']/g,
];
// The transcript export writes a standalone HTML file, outside the app.
const OUTSIDE_APP = new Set(["transcriptExport.ts"]);

function sources(dir: string): string[] {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) return entry.name === "__tests__" ? [] : sources(full);
    return /\.(tsx?|css)$/.test(entry.name) && !OUTSIDE_APP.has(entry.name) ? [full] : [];
  });
}

describe("every text follows the text size", () => {
  it("sizes text and line heights in rem, never in fixed pixels", () => {
    const root = path.resolve(__dirname, "..");
    const found = sources(root).flatMap((file) => {
      const text = fs.readFileSync(file, "utf8");
      return FIXED_TEXT.flatMap((pattern) => [...text.matchAll(pattern)].map((match) => `${path.relative(root, file)}: ${match[0].trim()}`));
    });
    // Write px / 16 in rem instead: 13px is 0.8125rem, which follows the root size.
    expect(found).toEqual([]);
  });
});

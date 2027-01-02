// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";
import { defaultSettings, useSettings } from "../app/settings";
import { themeInUse, withSystem, withTheme } from "../app/themes";
import type { ThemeChoice } from "../types";

describe("resolving the theme", () => {
  const inUse = (choice: ThemeChoice) => [themeInUse(choice, false), themeInUse(choice, true)];

  it("keeps a chosen theme by day and by night, and follows the system between two", () => {
    expect(inUse({ theme: "light" })).toEqual(["light", "light"]);
    expect(inUse({ theme: "midnight" })).toEqual(["midnight", "midnight"]);
    expect(inUse({ theme: "system" })).toEqual(["light", "dark"]);
    expect(inUse({ theme: "system", lightTheme: "white", darkTheme: "black" })).toEqual(["white", "black"]);
  });

  it("never shows a dark theme by day, whatever is saved", () => {
    expect(inUse({ theme: "system", lightTheme: "black", darkTheme: "white" })).toEqual(["light", "dark"]);
  });

  it("gives a chosen theme back after matching the system", () => {
    const after = (choice: ThemeChoice, ...changes: ((now: ThemeChoice) => Partial<ThemeChoice>)[]) => changes.reduce((now, change) => ({ ...now, ...change(now) }), choice);
    const on = (now: ThemeChoice) => withSystem(now, true, false);
    const off = (now: ThemeChoice) => withSystem(now, false, false);
    expect(themeInUse(after({ theme: "white" }, on), false)).toBe("white");
    expect(after({ theme: "white" }, on, off).theme).toBe("white");
    // By day, Black is the theme of the other side from then on.
    expect(inUse(after({ theme: "black" }, on))).toEqual(["light", "black"]);
  });

  it("goes on matching the system when a theme is picked", () => {
    const choice: ThemeChoice = { theme: "system", darkTheme: "black" };
    expect(inUse({ ...choice, ...withTheme(choice, "paper") })).toEqual(["paper", "black"]);
  });

  it("starts a new install on the system's theme", () => {
    expect(defaultSettings.theme).toBe("system");
  });
});

/** A media query the test can flip, as the operating system would. */
function fakeSystem(dark: boolean) {
  const listeners = new Set<() => void>();
  const query = {
    matches: dark,
    addEventListener: vi.fn((_: string, listener: () => void) => listeners.add(listener)),
    removeEventListener: vi.fn((_: string, listener: () => void) => listeners.delete(listener)),
  };
  window.matchMedia = vi.fn(() => query) as unknown as typeof window.matchMedia;
  return {
    query,
    listeners,
    flip(next: boolean) {
      query.matches = next;
      for (const listener of [...listeners]) listener();
    },
  };
}

afterEach(() => {
  localStorage.clear();
  document.body.classList.remove("dark");
});

describe("following the system", () => {
  it("follows the operating system while the app is open, and stops when a fixed theme is chosen", () => {
    const system = fakeSystem(false);
    const { result } = renderHook(() => useSettings(true));
    expect(document.body.classList.contains("dark")).toBe(false);

    act(() => system.flip(true));
    expect(document.body.classList.contains("dark")).toBe(true);

    act(() => result.current[1]((prev) => ({ ...prev, theme: "light" })));
    expect(document.body.classList.contains("dark")).toBe(false);
    expect(system.listeners.size).toBe(0);

    act(() => system.flip(true));
    expect(document.body.classList.contains("dark")).toBe(false);
  });
});

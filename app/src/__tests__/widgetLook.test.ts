// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it } from "vitest";
import { widgetLooks } from "../chat/widgetLook";

/** The look a drawn page starts with. It follows the app, and gives way to anything the page sets itself. */

const css = readFileSync("src/chat/widgetLook.css", "utf8");

afterEach(() => {
  document.body.className = "";
  document.body.removeAttribute("style");
  document.documentElement.removeAttribute("style");
});

describe("the look of a drawn page", () => {
  it("has the app's colours and text size, also of a theme the user made", () => {
    document.body.className = "dark";
    document.body.style.setProperty("--surface-canvas", "#102030");
    document.body.style.setProperty("--accent", "#ff00aa");
    document.documentElement.style.fontSize = "20px";
    const [app, other] = widgetLooks();
    expect([app.dark, other.dark]).toEqual([true, false]);
    expect(app.css).toContain("--canvas:#102030");
    expect(app.css).toContain("--accent:#ff00aa");
    for (const look of [app, other]) expect(look.css).toContain("--rem:20px");
    expect(other.css).toContain("--canvas:#ffffff");
  });

  it("brings its font along and loads nothing", () => {
    for (const { css: whole } of widgetLooks()) expect([...whole.matchAll(/url\(["']?(.{5})/g)].every(([, start]) => start === "data:")).toBe(true);
  });

  it("gives way to every rule of the page: it names tags only inside :where()", () => {
    const rules = css.replace(/\/\*[\s\S]*?\*\//g, "").replace(/@media[^{]*\{/g, "");
    const selectors = [...rules.matchAll(/([^{}]+)\{[^{}]*\}/g)].map(([, selector]) => selector.trim());
    expect(selectors.length).toBeGreaterThan(30);
    // Stopping movement is the one thing a page may not undo.
    const strong = selectors.filter((selector) => !/^(:where\(.*\))?(::[\w-]+)?$/.test(selector));
    expect(strong).toEqual(["*, ::before, ::after"]);
  });

  it("styles scroll bars nowhere but off Apple's systems, where a styled one never hides", () => {
    for (const sheet of [css, readFileSync("src/index.css", "utf8")]) {
      const rest = sheet.replace(/@supports not \(font: -apple-system-body\) \{[\s\S]*?\n\}/g, "");
      expect(sheet).toContain("::-webkit-scrollbar-thumb");
      expect(rest).not.toContain("::-webkit-scrollbar");
    }
  });

  it("sizes text in rem, so it follows the settings", () => {
    expect(css).not.toMatch(/font(-size)?:[^;{}]*\d(px|pt)/);
  });
});

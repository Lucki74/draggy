// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { fitTables, holdWindow } from "../chat/drawing/fit";

/** What a page is given so that it fits its frame. The engines lay out nothing here, so the heights themselves are
 * measured in a real one. */

afterEach(() => {
  document.head.replaceChildren();
  document.body.replaceChildren();
  document.documentElement.removeAttribute("style");
});
const style = (css: string) => document.head.append(Object.assign(document.createElement("style"), { textContent: css }));
const of = (selector: string) => getComputedStyle(document.querySelector(selector)!);

describe("a page that is sized by its window", () => {
  it("keeps the window it was measured in, in its style sheets and on its elements", () => {
    style(".scene{height:100vh} .room{min-height:calc(100dvh - 40px)!important} .half{height:50svh} .veil{position:fixed;height:100vh} @media all{.deep{height:100vh}}");
    document.body.innerHTML = `<i class="scene"></i><i class="room"></i><i class="half"></i><i class="veil"></i><i class="deep"></i><i id="own" style="height:25vh"></i>`;
    holdWindow(document, 320);
    expect([".scene", ".half", ".deep", "#own"].map((selector) => of(selector).height)).toEqual(["320px", "160px", "320px", "80px"]);
    expect(of(".room").minHeight).not.toContain("vh");
    const veil = [...document.styleSheets[0].cssRules].find((rule) => rule.cssText.startsWith(".veil"))!;
    expect(veil.cssText).toContain("100vh");
  });

  it("counts shares of the window from a height that stays", () => {
    style("html,body{height:100%}");
    holdWindow(document, 320);
    expect(document.documentElement.style.height).toBe("320px");
  });

  it("is left alone where nothing goes by the window", () => {
    style("body{padding:20px} .card{height:100%;width:50vw}");
    const before = document.styleSheets[0].cssRules[1].cssText;
    holdWindow(document, 320);
    expect(document.documentElement.getAttribute("style")).toBeNull();
    expect(document.styleSheets[0].cssRules[1].cssText).toBe(before);
  });
});

describe("a table wider than the page", () => {
  /** Lays a page 400 wide out by hand: a table is as wide as its text, or as its place once it scrolls. */
  const layOut = (html: string) => {
    document.body.innerHTML = html;
    const wide = (element: Element, width: () => number) => {
      element.getBoundingClientRect = () => ({ left: 0, right: width() }) as DOMRect;
      Object.defineProperties(element, { clientWidth: { get: width, configurable: true }, scrollWidth: { get: () => 848, configurable: true } });
    };
    for (const box of [document.documentElement, document.body, ...document.querySelectorAll("div")]) wide(box, () => 400);
    for (const table of document.querySelectorAll("table")) wide(table, () => (table.style.overflowX === "auto" ? 400 : Number(table.dataset.width)));
  };
  const scrolls = () => [...document.querySelectorAll<HTMLElement>("body *, body")].filter((element) => element.style.overflowX === "auto").map(({ id }) => id);

  it("scrolls by itself, and nothing else does", () => {
    layOut(`<a-scene></a-scene><div><table id="moons" data-width="848"></table></div><table id="small" data-width="400"></table>`);
    fitTables(document);
    fitTables(document);
    expect(scrolls()).toEqual(["moons"]);
  });

  it("is left alone in a box that scrolls already", () => {
    layOut(`<div style="overflow-x:scroll"><table id="moons" data-width="848"></table></div>`);
    fitTables(document);
    expect(scrolls()).toEqual([]);
  });
});

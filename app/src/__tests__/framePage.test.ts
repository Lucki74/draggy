// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { buildFramePage, frameLooks } from "../chat/framePage";

/** The document an isolated frame shows. Its scripts run, but only with the nonce, and after the app's own. */

const build = (source: string) => {
  const { html, nonce } = buildFramePage(source);
  return { html, nonce, page: new DOMParser().parseFromString(html, "text/html") };
};
/** Without the app's own script, which comes first. */
const scripts = (page: Document) => [...page.querySelectorAll("script")].slice(1);
/** Without what writes an error down. */
const codeOf = (script: HTMLScriptElement) => script.text.replaceAll("try{", "").replaceAll("}catch(error){throw draggyNote(error)}", "");

afterEach(() => {
  document.body.className = "";
  document.documentElement.removeAttribute("style");
});

describe("the page of an isolated frame", () => {
  it("runs the app's script first, then the page's own, all with the nonce of this page", () => {
    const { nonce, page } = build("<p>hi</p><script>one()</script><script type='module'>two()</script>");
    const all = [...page.querySelectorAll("script")];
    expect(all[0].text).toContain("startFramePage(");
    expect(all[0].parentElement).toBe(page.head);
    expect(scripts(page).map(codeOf)).toEqual(["one()", "two()"]);
    expect(all.every((script) => script.getAttribute("nonce") === nonce)).toBe(true);
    expect(build("<p>hi</p>").nonce).not.toBe(nonce);
  });

  it("gives data in a script no nonce and keeps it as it was", () => {
    const { page } = build(`<script type="application/json" nonce="mine">{"a":"<iframe >"}</script>`);
    expect(scripts(page)[0].hasAttribute("nonce")).toBe(false);
    expect(scripts(page)[0].text).toBe(`{"a":"<iframe >"}`);
  });

  it.each([
    ["a script file", `<script src="https://outside.example/a.js"></script>`],
    ["an import map", `<script type="importmap">{}</script>`],
    ["loading rules", `<script type="speculationrules">{}</script>`],
    ["a script in a drawing", "<svg><script>x()</script></svg>"],
  ])("leaves out %s", (_, source) => {
    expect(scripts(build(source).page)).toEqual([]);
  });

  it.each(["link", "iframe", "frame", "object", "embed", "portal", "fencedframe", "base"])("has no <%s>, however it is written", (tag) => {
    const { page } = build(`<div><${tag} href="a" src="a"></${tag}><${tag.toUpperCase()}/x></div><template><${tag} src=a></template><p title="<${tag} >">x</p>`);
    expect(page.querySelector(tag)).toBeNull();
    expect(page.querySelector("template")?.content.querySelector(tag) ?? null).toBeNull();
  });

  it("keeps no script that would wait for something to run", () => {
    const { html } = buildFramePage(`<script id="a"></script><script id="b"> </script><script id="c" nomodule>one()</script><script id="d" language="vb" for="window" event="onload">two()</script>`);
    expect(html).not.toMatch(/id="[abc]"/);
    expect(html).toMatch(/<script id="d" nonce="[0-9a-f]{32}">/);
  });

  it("drops rules a page would set for its own document", () => {
    const { page } = build(`<meta http-equiv="refresh" content="0"><meta HTTP-EQUIV="Content-Security-Policy" content="x"><p>x</p>`);
    expect(page.querySelector("meta[http-equiv]")).toBeNull();
  });

  it.each(["", `<meta charset="windows-1252">`])("reads as UTF-8 whatever the page says about its characters: %s", (own) => {
    const { html, page } = build(`<head>${own}</head><table><th>Größe ↑</th></table><script>show("↓ ü")</script>`);
    expect(html).toMatch(/^<!doctype html>\n<html><head><meta charset="utf-8">/);
    expect(page.querySelector("th")?.textContent).toBe("Größe ↑");
    expect(codeOf(scripts(page)[0])).toBe(`show("↓ ü")`);
  });

  it("cannot be made to put code in another place by a mark of its own", () => {
    const { page } = build("<p>/*0:0*/</p><script>x()</script>");
    expect(page.querySelector("p")?.textContent).toBe("/*0:0*/");
  });

  it("puts the question of loopGuard.ts in every script, and leaves out one it cannot read", () => {
    expect(codeOf(scripts(build("<script>while (true) x()</script>").page)[0])).toBe("while (true) {draggyStep();x()}");
    expect(buildFramePage("<script>fine()</script>").isMissingScripts).toBe(false);
    const { html, isMissingScripts } = buildFramePage("<p>x</p><script>let = = ;</script><script>fine()</script>");
    expect(isMissingScripts).toBe(true);
    expect(html).not.toContain("let = =");
  });

  it.each([
    [true, "a library translates them", `<script src="https://outside.example/react.js"></script><script type="text/babel">draw(<App />)</script>`],
    [true, "they come from outside", `<p>x</p><script src="https://outside.example/a.js"></script>`],
    [true, "they are built on a file", `<script type="module">import { draw } from "https://outside.example/a.js"; draw()</script>`],
    [false, "one of them is its own", `<script src="https://outside.example/a.js"></script><script>fine()</script>`],
    [false, "its buttons work without the file", `<script src="https://outside.example/a.js"></script><button onclick="add(1)">x</button>`],
    [false, "there is only data", `<script type="application/json">{}</script><script type="importmap">{}</script>`],
  ])("misses its scripts (%s) when %s", (isMissing, _, source) => {
    expect(buildFramePage(source).isMissingScripts).toBe(isMissing);
  });

  it("hands over handlers with a loop as functions, and none that could end the script they are in", () => {
    const { page } = build(`<button onclick="for (const a of all) add('<b>')">a</button><button onclick="while (1) x('</script><script>')">b</button><button onclick="add(1)">c</button>`);
    const [handlers, ...others] = scripts(page);
    expect(others).toEqual([]);
    expect(codeOf(handlers)).toContain(`draggyHandlers([["for (const a of all) add('<b>')",(function(event){draggyStep();with(document)`);
    expect(handlers.text).toContain("{draggyStep();add('<b>')}");
    expect(handlers.text).not.toContain("while");
    expect(scripts(build("<button onclick='add(1)'>c</button>").page)).toEqual([]);
  });

  it("adds less than 40 KB of its own to a page", () => {
    const { html } = buildFramePage("<p>x</p>", { arrival: { isStill: false } });
    expect(html).toContain("draggyPage.startPage(");
    expect(new Blob([html]).size).toBeLessThan(40 * 1024);
  });

  it("brings fonts along once, whatever the number of looks", () => {
    const { html } = buildFramePage("<p>x</p>", { fonts: "@font-face{font-family:Mine}" });
    expect(html.split("font-family:Mine")).toHaveLength(2);
  });

  it("starts in the app's theme and text size, with the opposite look to fall back on", () => {
    document.body.className = "dark";
    document.documentElement.style.fontSize = "20px";
    const looks = frameLooks();
    expect(looks.map((look) => look.dark)).toEqual([true, false]);
    for (const { css } of looks) expect(css).toContain("font:20px/1.5");
    expect(build("<p>x</p>").page.getElementById("draggy-look")?.textContent).toBe(looks[0].css);
  });
});

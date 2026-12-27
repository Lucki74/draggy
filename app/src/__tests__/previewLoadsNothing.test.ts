// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { sanitizeHtml } from "../chat/htmlPreview";

const OUTSIDE = "https://outside.example/a.png";

describe("a file preview loads nothing from outside", () => {
  it.each([
    `<style>@import "${OUTSIDE}";</style>`,
    `<style>@\\69mport url(${OUTSIDE});</style>`,
    `<style>p{background:url("${OUTSIDE}")}</style>`,
    `<style>p{background:url(${OUTSIDE}`,
    `<style>p{background:\\75 rl(${OUTSIDE})}</style>`,
    `<style>p{background:-webkit-image-set("${OUTSIDE}" 1x)}</style>`,
    `<style>@font-face{font-family:a;src:url(${OUTSIDE})}</style>`,
  ])("from %s", (html) => {
    const css = sanitizeHtml(`${html}<p>x</p>`, false, true);
    expect(css).not.toMatch(/@import|(?<![\w-])(url|src|(-webkit-)?image-set)\(|\\/i);
  });

  it("when written-out escapes would end the style tag", () => {
    const page = document.createElement("div");
    page.innerHTML = sanitizeHtml(`<style>p{background:url(x)}\\3c/style\\3e \\3cimg src=${OUTSIDE}\\3e </style><p>x</p>`, false, true);
    expect(page.querySelector("img")).toBeNull();
    expect(page.querySelector("p")?.textContent).toBe("x");
  });

  it.each(["styexpression()le", "styjavascript:le", "styldata:e", "st<yle", "style", "STYvbscript:LE"])("when a cleaned </%s> would end the style tag", (end) => {
    const page = document.createElement("div");
    page.innerHTML = sanitizeHtml(`<style></${end}><img src=${OUTSIDE} onerror=x()></style><p>x</p>`, false, true);
    expect(page.querySelector("[src^=http], [onerror]")).toBeNull();
  });

  it.each([
    `p{background:urexpression()l(${OUTSIDE})}`,
    `p{background:urexpression(l(${OUTSIDE})}`,
    `p{background:udata:rl(${OUTSIDE})}`,
    `p{background:u<rl(${OUTSIDE})}`,
    `@imjavascript:port "${OUTSIDE}";`,
    `@im<port "${OUTSIDE}";`,
    `@imexpression()port "${OUTSIDE}"; p{background:url(x)}`,
  ])("when cleaning could join a loading name in %s", (css) => {
    const cleaned = sanitizeHtml(`<style>${css}</style><p>x</p>`, false, true);
    expect(cleaned).not.toMatch(/@import|(?<![\w-])(url|src|(-webkit-)?image-set)\(/i);
  });

  it.each(["image-set('X' 1x)", "u\\72l(X)", "u\\72&#13;&#10;l(X)", "image('X')", "image(ltr 'X')", "url(X)"])("from an inline style with %s", (value) => {
    const html = sanitizeHtml(`<p style="background:${value.replace("X", OUTSIDE)}">x</p><svg><rect fill="url(${OUTSIDE}#a)"></rect></svg>`);
    expect(html).not.toContain("outside.example");
  });

  it.each([
    ["an unknown tag", `<center><p><img src="${OUTSIDE}"></p></center>`],
    ["unknown tags in each other", `<center><font><img src="${OUTSIDE}" onerror="x()"></font></center>`],
    ["a style in a drawing", `<svg><style>&lt;img src="${OUTSIDE}"&gt;</style></svg>`],
  ])("from a picture in %s", (_, html) => {
    const page = document.createElement("div");
    page.innerHTML = sanitizeHtml(html, false, true);
    expect(page.querySelector("[src], [onerror]")).toBeNull();
  });

  it("nor runs anything from a style tag, which keeps only the screen it is for", () => {
    const page = document.createElement("div");
    page.innerHTML = sanitizeHtml('<p>x</p><style onload="x()" id="a" class="b" media="print">p{color:red}</style><style media="url(x)"></style>', false, true);
    expect([...page.querySelectorAll("style")].map((style) => [...style.attributes].map(({ name, value }) => `${name}=${value}`))).toEqual([["media=print"], []]);
  });

  it.each(["svg><foreignObject", "svg><desc", "svg><title", "math><mtext", "svg><g><foreignObject><p"])("from a style in <%s>, which is read twice", (outer) => {
    const page = document.createElement("div");
    page.innerHTML = sanitizeHtml(`<p>x</p><${outer}><style>p{background:&#117;rl(${OUTSIDE})}</style>`, false, true);
    expect(page.querySelector("style")).toBeNull();
    expect(page.querySelector("p")?.textContent).toBe("x");
  });

  it.each([
    "<table><style>p{color:red}</style><p>x</p></table>",
    "<p><center><p>x</p></center></p>",
    "<svg><p>x</p></svg>",
    "<ul><li>x<li>y</ul><form><form><p>x</form>",
  ])("as what it writes for %s reads back as itself", (html) => {
    const page = document.createElement("div");
    page.innerHTML = sanitizeHtml(html, false, true);
    expect(page.textContent).toContain("x");
    expect(page.innerHTML).toBe(sanitizeHtml(html, false, true));
  });

  it("and keeps ordinary style sheets", () => {
    expect(sanitizeHtml("<style>@media (width < 600px){p{color:red}}</style><p>x</p>", false, true)).toContain("@media (width < 600px){p{color:red}}");
    expect(sanitizeHtml("<style>p > a{color:red;content:'\\2192 \\''}</style><p>x</p>", false, true)).toContain("p > a{color:red;content:'\\2192 \\''}");
  });
});

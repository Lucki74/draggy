// @vitest-environment jsdom
import { afterEach, beforeAll, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { sanitizeHtml } from "../chat/htmlPreview";
import { INLINE_COMPONENTS, MARKDOWN_COMPONENTS } from "../chat/markdown";
import mermaid from "mermaid";
import { loadsFromWeb, renderMermaid } from "../chat/mermaid";
import { safeStyle } from "../chat/safeCss";
import { SettledMarkdown } from "../chat/SettledMarkdown";
import StreamingMarkdown from "../chat/StreamingMarkdown";
import { uiText } from "../i18n";

/** Nothing a model writes may load a file from outside before the user clicks on it. */

const OUTSIDE = "https://outside.example/a.png";

const REPLIES: [string, string][] = [
  ["a Markdown picture", `![x](${OUTSIDE})`],
  ["an img tag", `<img src="${OUTSIDE}" srcset="${OUTSIDE} 2x">`],
  ["a picture tag", `<picture><source srcset="${OUTSIDE}"><img src="https://upload.wikimedia.org/a.png"></picture>`],
  ["a background", `<div style="background:url(${OUTSIDE})">x</div>`],
  ["a quoted background", `<div style="color:red;background-image:url('${OUTSIDE}')">x</div>`],
  ["an escaped url", `<div style="background:u\\72l(${OUTSIDE})">x</div>`],
  ["an image set", `<div style="background-image:image-set('${OUTSIDE}' 1x)">x</div>`],
  ["a CSS variable", `<div style="--a:url(${OUTSIDE});background:var(--a)">x</div>`],
  ["a list marker, border, mask and cursor", `<ul style="list-style:url(${OUTSIDE});border-image:url(${OUTSIDE}) 1;mask:url(${OUTSIDE});cursor:url(${OUTSIDE}),auto"><li>x</li></ul>`],
  ["a style tag", `<style>@import "${OUTSIDE}"; p{background:url(${OUTSIDE})}</style>\n\nx`],
  ["an SVG", `<svg><image href="${OUTSIDE}"/><use href="${OUTSIDE}#a"/><rect filter="url(${OUTSIDE}#f)"/></svg>`],
  ["media", `<video src="${OUTSIDE}" poster="${OUTSIDE}"></video><audio src="${OUTSIDE}"></audio>`],
  ["frames and links", `<iframe src="${OUTSIDE}"></iframe><embed src="${OUTSIDE}"><object data="${OUTSIDE}"></object><link rel="stylesheet" href="${OUTSIDE}">`],
  ["a table background", `<table background="${OUTSIDE}"><tr><td background="${OUTSIDE}">x</td></tr></table>`],
  ["an image input", `<input type="image" src="${OUTSIDE}">`],
  ["a formula", `$\\includegraphics{${OUTSIDE}}$ \\(\\htmlStyle{background:url(${OUTSIDE})}{x}\\)`],
];

/** Every address in the page that a browser would fetch by itself. */
function loaded(root: Element): string[] {
  const found: string[] = [];
  for (const element of root.querySelectorAll("*")) {
    for (const { name, value } of element.attributes) {
      const link = name === "href" && element.tagName === "A";
      if (!link && /^(src|srcset|poster|background|data|href|xlink:href|style|filter)$/.test(name) && value.includes("outside.example")) {
        found.push(`${element.tagName} ${name}=${value}`);
      }
    }
    if (element.tagName === "STYLE") found.push(element.textContent ?? "");
  }
  return found;
}

afterEach(cleanup);

describe("a reply loads nothing from outside", () => {
  it.each(REPLIES)("with %s", (_, source) => {
    for (const components of [MARKDOWN_COMPONENTS, INLINE_COMPONENTS, undefined]) {
      expect(loaded(render(<SettledMarkdown source={source} components={components} />).container)).toEqual([]);
      expect(loaded(render(<StreamingMarkdown source={source} components={components} streaming animateOnMount={false} />).container)).toEqual([]);
    }
  });

  it("until the user clicks the picture, in reasoning too", () => {
    for (const components of [MARKDOWN_COMPONENTS, undefined]) {
      const { container } = render(<SettledMarkdown source={`![x](${OUTSIDE})`} components={components} />);
      fireEvent.click(container.querySelector("button")!);
      expect(container.querySelector("img")?.getAttribute("src")).toBe(OUTSIDE);
      cleanup();
    }
  });

  it("and keeps the styles that only change how text looks", () => {
    const root = render(<SettledMarkdown source={'<span style="color: #0066cc; font-weight: bold; position: fixed">x</span>'} />).container;
    expect(root.querySelector("span")?.getAttribute("style")).toBe("color: rgb(0, 102, 204); font-weight: bold;");
    for (const style of [
      "text-align: right",
      "background: #eee",
      "padding: 4px 8px",
      "border-left: 3px solid rgb(1, 2, 3)",
      "border-top-left-radius: 4px",
      "color: rgba(0 0 0 / 50%)",
      "display: flex",
    ]) {
      expect(safeStyle(style)).toBe(style);
    }
    for (const style of ["margin-top: -500px", "margin: 0 -2em", "text-indent: -.5em", "margin:-1px"]) expect(safeStyle(style)).toBe("");
    expect(safeStyle("color; : red; COLOR : Red;;")).toBe("color: Red");
  });
});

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
    ["an unknown tag", `<dialog><p><img src="${OUTSIDE}"></p></dialog>`],
    ["unknown tags in each other", `<dialog><font><img src="${OUTSIDE}" onerror="x()"></font></dialog>`],
    ["a style in a drawing", `<svg><style>&lt;img src="${OUTSIDE}"&gt;</style></svg>`],
  ])("from a picture in %s", (_, html) => {
    const page = document.createElement("div");
    page.innerHTML = sanitizeHtml(html, false, true);
    expect(page.querySelector("[src], [onerror]")).toBeNull();
  });

  const FIELD_NAMES = [
    "children", "childNodes", "attributes", "tagName", "firstChild", "lastElementChild", "classList", "content",
    "remove", "removeAttribute", "replaceWith", "append", "appendChild", "querySelectorAll", "matches", "innerHTML",
  ];
  const PARTS = `<iframe srcdoc="<p>in a frame</p>"></iframe><script>x()</script><dialog><p onclick="x()">x</p></dialog>`;

  it.each(FIELD_NAMES)("from a form with a field named %s, writing or not", (name) => {
    // As in a browser: a form answers with its own field before the DOM's member. jsdom leaves that out.
    let owner: object = Element.prototype;
    while (!Object.hasOwn(owner, name) && Object.getPrototypeOf(owner)) owner = Object.getPrototypeOf(owner);
    const member = Object.getOwnPropertyDescriptor(owner, name);
    onTestFinished(() => void Reflect.deleteProperty(HTMLFormElement.prototype, name));
    Object.defineProperty(HTMLFormElement.prototype, name, {
      configurable: true,
      get(this: HTMLFormElement) {
        const fields = this.querySelectorAll(`[name="${name}"], img[id="${name}"]`);
        if (fields.length) return fields.length > 1 ? fields : fields[0];
        return member?.get ? member.get.call(this) : member?.value;
      },
    });
    for (const field of [`<input name="${name}">`, `<input type="radio" name="${name}"><input type="radio" name="${name}">`, `<img id="${name}">`]) {
      for (const isWriting of [false, true]) {
        for (const allowStyles of [false, true]) {
          const page = document.createElement("div");
          page.innerHTML = sanitizeHtml(`<form onsubmit="x()">${field}<div>${field}</div>${PARTS}</form>`, isWriting, allowStyles);
          expect(page.querySelector("iframe, script, dialog, [srcdoc], [onclick], [onsubmit]")).toBeNull();
          expect(page.querySelector("p")?.textContent).toBe("x");
          expect(page.querySelectorAll(".ember-caret")).toHaveLength(isWriting ? 1 : 0);
        }
      }
    }
  });

  it.each(["body", "head", "createElement", "querySelectorAll"])("from a page with a picture or a form named %s", (name) => {
    for (const named of [`<img name="${name}">`, `<form name="${name}"></form>`]) {
      const page = document.createElement("div");
      page.innerHTML = sanitizeHtml(`<style>p{color:red}</style>${named}${PARTS}`, true, true);
      expect(page.querySelector("iframe, script, dialog, [srcdoc], [onclick]")).toBeNull();
      expect(page.querySelector("p")?.textContent).toBe("x");
      expect(page.querySelector("style")).not.toBeNull();
    }
  });

  it("nor runs anything from a style tag, which keeps only the screen it is for", () => {
    const page = document.createElement("div");
    page.innerHTML = sanitizeHtml('<style onload="x()" id="a" class="b" media="print">p{color:red}</style><style media="url(x)"></style><p>x</p>', false, true);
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
    "<p><dialog><p>x</p></dialog></p>",
    "<svg><p>x</p></svg>",
    "<ul><li>x<li>y</ul><form><form><p>x</form>",
  ])("as what it writes for %s reads back as itself", (html) => {
    const page = document.createElement("div");
    page.innerHTML = sanitizeHtml(html, false, true);
    expect(page.textContent).toContain("x");
    expect(page.innerHTML).toBe(sanitizeHtml(html, false, true));
  });

  it("and keeps blank lines at the start of a text, and the order of the styles", () => {
    const page = document.createElement("div");
    page.innerHTML = sanitizeHtml("<style>p{color:red}</style><style>p{color:blue}</style><pre>\n\n  x</pre><textarea>\n\ny</textarea>", false, true);
    expect(page.querySelector("pre")?.textContent).toBe("\n  x");
    expect(page.querySelector("textarea")?.textContent).toBe("\ny");
    expect([...page.querySelectorAll("style")].map((style) => /red|blue/.exec(style.textContent ?? "")?.[0])).toEqual(["red", "blue"]);
  });

  it("and keeps ordinary style sheets", () => {
    expect(sanitizeHtml("<style>@media (width < 600px){p{color:red}}</style><p>x</p>", false, true)).toContain("@media (width < 600px){p{color:red}}");
    expect(sanitizeHtml("<style>p > a{color:red;content:'\\2192 \\''}</style><p>x</p>", false, true)).toContain("p > a{color:red;content:'\\2192 \\''}");
  });
});

describe("a diagram loads nothing from outside", () => {
  /** What the first drawing loads. A busy computer needs longer for it than a test waits. */
  beforeAll(async () => {
    // jsdom measures no text, and the library cannot place a label without its size.
    Object.assign(SVGElement.prototype, {
      getBBox: () => ({ x: 0, y: 0, width: 40, height: 16 }),
      getComputedTextLength: () => 40,
    });
    await renderMermaid("flowchart TD\nA-->B");
  }, 60_000);

  let requested: string[];
  beforeEach(() => {
    requested = [];
    vi.stubGlobal("Image", class {
      set src(address: string) {
        requested.push(address);
      }
      decode = async () => {
        throw new Error("no picture");
      };
    });
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it.each([
    `flowchart TD\nA@{ img: "${OUTSIDE}", label: "x" }`,
    `flowchart TD\nA@{ "\\x69mg": "${OUTSIDE}" }`,
    `flowchart TD\nA@{ "\\U00000069mg": "${OUTSIDE}" }`,
    `flowchart TD\nA@{ shape: rect, label: &key img, *key : "${OUTSIDE}" }`,
    `sequenceDiagram\nparticipant A\nproperties A: {"icon": "${OUTSIDE}"}\nA->>A: x`,
    `flowchart TD\nA-->B\nstyle A background-image:url(${OUTSIDE})`,
    `%%{init: {"themeCSS": "p{background:url(${OUTSIDE})}"}}%%\nflowchart TD\nA-->B`,
    `flowchart TD\nA["<img src='${OUTSIDE}'>"]`,
    `flowchart TD\nA@%%{x}%%{ img: "${OUTSIDE}", label: "x" }`,
    `flowchart TD\nA@{ i%%{x}%%mg: "${OUTSIDE}", label: "x" }`,
    `flowchart TD\nA["<im%%{x}%%g sr%%{x}%%c='${OUTSIDE}'>"]`,
    `sequenceDiagram\nparticipant A\nprop%%{x}%%erties A: {"icon": "${OUTSIDE}"}\nA->>A: x`,
    `---\nconfig:\n  themeCSS: "rect{mask:ur\\\n    l(${OUTSIDE})}"\n---\nflowchart TD\nA-->B`,
    `---\nconfig:\n  themeCSS: "rect{--a:u/**/rl(${OUTSIDE});mask:var(--a)}"\n---\nflowchart TD\nA-->B`,
    `---\nconfig:\n  themeCSS: "rect{--a:u//\\nrl(${OUTSIDE});mask:var(--a)}"\n---\nflowchart TD\nA-->B`,
    `%%{init: {"themeCSS": "rect{--a:u/**/rl(${OUTSIDE})}"}}%%\nflowchart TD\nA-->B`,
  ])("%s", async (source) => {
    expect(await renderMermaid(source)).toEqual({ ok: false, error: uiText("mermaidLoadsFromWeb") });
    expect(requested).toEqual([]);
  });

  const formula = (label: string) => `sequenceDiagram\nparticipant A as ${label}\nA->>A: x`;
  it.each([
    formula(`$$x$$ <img alt='>' src='${OUTSIDE}'>`),
    formula(`$$x$$ <img alt=">" src="${OUTSIDE}">`),
    formula(`$$x$$ <video title='>' poster='${OUTSIDE}'></video>`),
    formula(`$$x$$ <svg><image title='>' href='${OUTSIDE}'/></svg>`),
    formula(`<!-- > --><img alt='>' data-a='$$x$$' src='${OUTSIDE}'>`),
    formula(`$$x$$ #lt;img alt='#gt;' src='${OUTSIDE}'>`),
    `classDiagram\nclass A["$$x$$ &lt;img alt='&gt;' srcset='${OUTSIDE}'>"]`,
    `classDiagram\nclass A["$$x$$ &amp;lt;img alt='>' s#114;c='${OUTSIDE}'>"]`,
    formula(`#36;$x$#36; #60;img alt='>' s&#114;c='${OUTSIDE}'>`),
    `sequenceDiagram\nA->>A: $$x$$ <img alt='>' src='${OUTSIDE}'>`,
    `sequenceDiagram\nNote over A: $$x$$ <img alt='>' src='${OUTSIDE}'>`,
    `sequenceDiagram\nloop $$x$$ <img alt='>' src='${OUTSIDE}'>\nA->>A: x\nend`,
    `sequenceDiagram\nbox $$x$$ <img alt='>' src='${OUTSIDE}'>\nparticipant A\nend\nA->>A: x`,
    `classDiagram\nclass A["$$x$$ <img alt='>' src='${OUTSIDE}'>"]`,
    `classDiagram\nclass A {\n+b $$x$$ ~img s\\rc='${OUTSIDE}'~\n}`,
    `flowchart TD\nA@{ label: "\\u0024\\u0024x\\x24$ \\u003cimg alt='>' s\\x72c='${OUTSIDE}'>" }`,
    `architecture-beta\nservice a "<img alt='>' s#114;c='${OUTSIDE}'>"[A]`,
    `classDiagram\nclass A["$$x$$ &lt;<b$$></b$$>img alt='>' s#114;c='${OUTSIDE}'>"]`,
    formula("$$x$$ <b title='x'>y</b>"),
    formula("$$a<b=c$$ <i/title=x>"),
    `eventmodeling\ntf 01 evt Start { <img alt='>' s#114;c='${OUTSIDE}'> }`,
  ])("nor while its labels are measured: %s", async (source) => {
    const render = vi.spyOn(mermaid, "render");
    expect(await renderMermaid(source)).toEqual({ ok: false, error: uiText("mermaidLoadsFromWeb") });
    expect(render).not.toHaveBeenCalled();
  });

  it.each([
    formula("$$a < b$$<br/>$$c = d$$"),
    formula("$$a<b$$"),
    formula("$$a<b=c$$"),
    formula("$$a<b = c$$"),
    `sequenceDiagram\nA->>A: $$a<b$$\nNote over A: $$c=d$$`,
    formula("$$x = \\frac{1}{2}$$ costs $5"),
    `classDiagram\nclass A["$$x = y$$"] {\n+items List~int~\n}`,
    'architecture-beta\nservice a "DB"[A]',
  ])("while a formula or a plain icon text is drawn: %s", async (source) => {
    const render = vi.spyOn(mermaid, "render").mockResolvedValue({ svg: "<svg></svg>", diagramType: "" });
    expect(await renderMermaid(source)).toEqual({ ok: true, svg: "<svg></svg>" });
    expect(render).toHaveBeenCalledOnce();
  });

  it("while one that only has the word img in it is not taken for a picture", async () => {
    const result = await renderMermaid('flowchart TD\nA@{ shape: cyl }\nA --> img["Pictures"]');
    expect(result).toMatchObject({ ok: true });
  });

  it("and an ordinary one with addresses, links and shapes is still drawn", () => {
    for (const source of [
      'flowchart LR\nA["https://api.example.com/v1"] --> B{Image ready?}\nclick A href "https://example.com"',
      'flowchart TD\nA["x < y"]\nB["style = bold"]\nstyle A fill:#eee',
      'flowchart TD\nA@{ shape: cyl, label: "Store" }\nstyle A fill:#eee',
      "classDiagram\nclass Settings {\n  properties: Map\n  +image(name)\n}",
      "sequenceDiagram\nA->>B: read the properties\nB-->>A: icon",
    ]) {
      expect(loadsFromWeb(source), source).toBe(false);
    }
  });
});

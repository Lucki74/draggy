// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render } from "@testing-library/react";
import ReactMarkdown from "react-markdown";
import { FilePreview } from "../chat/FilePreview";
import { sanitizeHtml } from "../chat/htmlPreview";
import { DOCUMENT_REMARK_PLUGINS, REHYPE_PLUGINS, REMARK_PLUGINS } from "../chat/markdown";

/** The app's own styles are for the app: a reply or a previewed file cannot borrow them. */

afterEach(cleanup);

const reply = (source: string, remarkPlugins = REMARK_PLUGINS) =>
  render(
    <ReactMarkdown remarkPlugins={remarkPlugins} rehypePlugins={REHYPE_PLUGINS}>
      {source}
    </ReactMarkdown>,
  ).container;

/** Every class in a reply with the tag it is on, but only the outer one of a formula. */
const classesIn = (root: HTMLElement) =>
  [...root.querySelectorAll("[class]")]
    .filter((element) => !element.parentElement?.closest(".katex"))
    .map((element) => `${element.localName}.${[...element.classList].join(".")}`);

describe("a reply keeps the classes that its own features need", () => {
  it.each([
    ["a code block", "```ts\nconst a = 1;\n```", ["code.language-ts"]],
    ["a language with signs in its name", "```c++\nint a;\n```\n\n```objective-c\nint a;\n```", ["code.language-c++", "code.language-objective-c"]],
    ["inline math", "Take $x^2$ and \\(y\\).", ["span.katex", "span.katex"]],
    ["display math", "$$\nx^2\n$$\n\n\\[y\\]", ["span.katex-display", "span.katex", "span.katex-display", "span.katex"]],
    ["a wrong formula", "$\\frac{1$", ["span.katex-error"]],
    ["a task list", "- [x] one\n- [ ] two\n\n1. [x] three", [
      "ul.contains-task-list", "li.task-list-item", "li.task-list-item", "ol.contains-task-list", "li.task-list-item",
    ]],
    ["a footnote", "One[^a].\n\n[^a]: Two.", ["section.footnotes", "h2.sr-only", "a.data-footnote-backref"]],
  ])("%s", (_, source, classes) => {
    expect(classesIn(reply(source))).toEqual(classes);
  });
});

describe("a reply cannot use the app's own styles", () => {
  it.each([
    '<div class="fixed inset-0">x</div>',
    '<p class="sr-only">x</p>',
    '<span class="language-ts fixed">x</span>',
    '<ul class="fixed contains-task-list"><li>x</li></ul>',
    '<code class="fixed language-ts">x</code>',
    "```ts&#10;fixed&#12;inset-0\nx\n```",
    "```ts&#32;fixed\nx\n```",
  ])("with %j", (source) => {
    for (const plugins of [REMARK_PLUGINS, DOCUMENT_REMARK_PLUGINS]) {
      const root = reply(source, plugins);
      expect(root.textContent).toContain("x");
      expect(root.querySelector(".fixed, .inset-0, .sr-only, span.language-ts")).toBeNull();
    }
  });

  it("or an id or name that the app looks for", () => {
    const root = reply('<a id="root" name="root" href="https://example.com">x</a>');
    expect(root.querySelector("#root, [name=root]")).toBeNull();
    expect(root.querySelector("a")?.id).toBe("user-content-root");
  });
});

describe("a previewed file stays inside its preview", () => {
  const page = '<div class="fixed" id="root"><label for="root">x</label><input name="root"><p style="position:fixed;color:red">y</p></div>';

  it.each(["report.docx", "report.pdf", "notes.md"])("without names of the app in %s, but with its inline styles", (filename) => {
    const { container } = render(<FilePreview filename={filename} content={page} />);
    expect(container.querySelector(".fixed, #root, [name=root], [for]")).toBeNull();
    expect(container.querySelector<HTMLElement>("p")?.style.color).toBe("red");
  });

  it.each(["report.docx", "page.html"])("in a box that nothing of %s can leave or restyle", (filename) => {
    const { container } = render(<FilePreview filename={filename} content={page} fullHeight />);
    const box = container.querySelector(".contain-paint");
    expect(box?.querySelector("p")?.textContent).toBe("y");
    expect(box?.matches(".chrome-html-canvas")).toBe(false);
  });

  it.each([
    ["p{color:red}} b{color:blue}", "p{color:red}  b{color:blue}"],
    ["@media print{p{color:red}}}} b{color:blue}", "@media print{p{color:red}}   b{color:blue}"],
    ["/* { */} b{color:blue}", "/* { */  b{color:blue}"],
    ["p{content:'{'}} b{color:blue}", "p{content:'{'}  b{color:blue}"],
    ["p{content:'\\'{'}} b{color:blue}", "p{content:'\\'{'}  b{color:blue}"],
    ["p{content:'{\n}} b{color:blue}", "p{content:'{\n}  b{color:blue}"],
    [".a\\{ b{color:blue}}", ".a\\{ b{color:blue} "],
    ["p::after{content:'}'} b{color:blue}", "p::after{content:'}'} b{color:blue}"],
  ])("with the styles %j, whose extra braces end nothing", (css, kept) => {
    const page = new DOMParser().parseFromString(sanitizeHtml(`<style>${css}</style><p>x</p>`, false, true), "text/html");
    expect(page.querySelector("style")?.textContent).toBe(`@scope (.chrome-html-canvas) {\n${kept}\n}`);
  });

  it("while a web page keeps the names its own styles use", () => {
    const { container } = render(<FilePreview filename="page.html" content={`<style>.fixed{color:red}</style>${page}`} />);
    expect(container.querySelector("#root.fixed")).not.toBeNull();
  });
});

// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render } from "@testing-library/react";
import ReactMarkdown from "react-markdown";
import { FilePreview } from "../chat/FilePreview";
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

  it("in a box that nothing of a document can leave", () => {
    const { container } = render(<FilePreview filename="report.docx" content={page} />);
    expect(container.querySelector(".contain-paint")?.querySelector("p")?.textContent).toBe("y");
  });
});

describe("a web page has a shadow root of its own", () => {
  const open = (content: string, isWriting = false) => {
    const view = render(<FilePreview filename="page.html" content={content} isWriting={isWriting} />);
    const host = [...view.container.querySelectorAll("*")].find((element) => element.shadowRoot);
    if (!host?.shadowRoot) throw new Error("no page");
    return { ...view, host, root: host.shadowRoot };
  };
  const css = (root: ShadowRoot) => root.querySelector("body style")?.textContent;

  it("where its names do not meet the app's, and its own styles still use them", () => {
    const { container, root } = open('<style>.fixed{color:red}</style><p class="fixed" id="root" name="root">x</p>');
    expect(container.querySelector("#root, .fixed, [name=root], style")).toBeNull();
    expect(document.getElementById("root")).toBeNull();
    expect(getComputedStyle(root.querySelector("#root.fixed")!).color).toBe("rgb(255, 0, 0)");
  });

  it("inside a box of the app's, out of reach of its rules for the element that holds it", () => {
    const { host, root } = open("<style>:host{position:fixed!important;contain:none!important}</style><p>x</p>");
    expect(host.parentElement?.classList.contains("contain-paint")).toBe(true);
    expect(host.parentElement?.getRootNode()).toBe(document);
    expect(root.querySelector("html > body > p")?.textContent).toBe("x");
  });

  it("where rules for html and body find both, and :root means the page's html", () => {
    const { root } = open("<style>:root{--ink:red}html{color:blue}html > body{margin:3px}body p{color:green}</style><p>x</p>");
    expect(css(root)).toContain("html{--ink:red}html{color:blue}html > body{margin:3px}");
    expect(getComputedStyle(root.querySelector("html")!).color).toBe("rgb(0, 0, 255)");
    expect(getComputedStyle(root.querySelector("body")!).margin).toBe("3px");
    expect(getComputedStyle(root.querySelector("p")!).color).toBe("rgb(0, 128, 0)");
  });

  it("where a brace too many ends nothing but its own rule", () => {
    const { container, root } = open("<style>p{color:red} } .contain-paint{display:none} .x{</style><p>x</p>");
    expect(css(root)).toContain(".contain-paint{display:none}");
    expect(getComputedStyle(container.querySelector(".contain-paint")!).display).toBe("block");
  });

  it("which is filled again as the page is written, with the caret", () => {
    const { rerender, root, host } = open("<h1>One", true);
    expect(root.querySelector("h1 .ember-caret")).not.toBeNull();
    rerender(<FilePreview filename="page.html" content="<h1>One</h1><p>Two" isWriting />);
    expect(host.shadowRoot).toBe(root);
    expect(root.querySelectorAll("html")).toHaveLength(1);
    expect(root.querySelector("p .ember-caret")).not.toBeNull();
    rerender(<FilePreview filename="page.html" content="<h1>One</h1><p>Two</p>" />);
    expect(root.querySelector(".ember-caret")).toBeNull();
  });
});

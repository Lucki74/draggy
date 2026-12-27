// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render } from "@testing-library/react";
import { defaultSettings } from "../app/settings";
import { withImageTokens } from "../chat/AnswerImage";
import AssistantTurn from "../chat/AssistantTurn";
import { MARKDOWN_COMPONENTS } from "../chat/markdown";
import { SettledMarkdown } from "../chat/SettledMarkdown";
import StreamingMarkdown from "../chat/StreamingMarkdown";
import { blockStarts } from "../chat/streamReveal";
import type { Message, SearchStep } from "../types";
import { withoutControlChars } from "../utils";

/** A reply is shown as the model wrote it: code stays code, and TeX between its own marks becomes math. */

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const settled = (source: string) =>
  render(<SettledMarkdown source={source} components={MARKDOWN_COMPONENTS} />).container;
const streamed = (source: string) =>
  render(<StreamingMarkdown source={source} streaming animateOnMount={false} components={MARKDOWN_COMPONENTS} />).container;
const formulas = (root: HTMLElement) =>
  [...root.querySelectorAll('annotation[encoding="application/x-tex"]')].map((formula) => formula.textContent);
const displayed = (root: HTMLElement) => root.querySelectorAll(".katex-display").length;

const PATTERN = String.raw`/foo\(bar\)\[0\]/`;

describe("a whole reply", () => {
  const ignore = () => undefined;
  const turn = (steps: SearchStep[], text: string, live: boolean) => {
    const message: Message = { id: "a1", role: "assistant", content: text };
    return (
      <AssistantTurn msg={message} displayMsg={message} idx={1} text={text} steps={steps} live={live} isGenerating={live}
        isLast onRegenerate={ignore} onSwitchVersion={ignore} copiedIndex={null} copyToClipboard={ignore}
        settings={defaultSettings} totalVersions={1} currentVersionIndex={0} t={(key) => key} />
    );
  };
  const reply = (written: string, live: boolean) =>
    render(turn([{ id: "s1", type: "text", content: written, isComplete: true }], `Done\u0007: \`${PATTERN}\``, live)).container;

  it.each([false, true])("keeps its code and an unreadable character (live: %s)", (live) => {
    const root = reply(`Caf\uFFFD, see\n\n\`\`\`js\n${PATTERN}\n\`\`\``, live);
    expect(root.textContent).toContain("Caf\uFFFD, see");
    expect(root.textContent).toContain("Done: ");
    expect(root.textContent?.split(PATTERN)).toHaveLength(3);
  });

  // Taking an element out and putting it back starts its fade again and loads a frame in it anew.
  it.each([
    ["list", "ol", "1. One\n2. Two\n\nAnd more."],
    ["table", "table", "| a |\n| - |\n| One |\n\nAnd more."],
    ["quote", "blockquote", "> One\n\nAnd more."],
    ["code block", "pre", "```js\nconst one = 1;\n```\n\nAnd more."],
  ])("leaves a finished %s in the page when the model is done", (_, tag, written) => {
    vi.stubGlobal("matchMedia", () => ({ matches: true, addEventListener: ignore, removeEventListener: ignore }));
    const view = render(turn([{ id: "s1", type: "text", content: written, isComplete: false }], "", true));
    const block = view.container.querySelector(tag);
    expect(block).toBeTruthy();

    const changes = new MutationObserver(ignore);
    changes.observe(view.container, { childList: true, subtree: true });
    view.rerender(turn([], written, true));
    const taken = changes.takeRecords().flatMap((change) => [...change.removedNodes]);
    expect(taken.filter((node) => node.contains(block))).toEqual([]);
    expect(view.container.querySelector(tag)).toBe(block);
  });

  it("finds the address of a link and a footnote anywhere in it once the next message is sent", () => {
    const text = "See [the manual][1] and this.[^a]\n\nMore.\n\n[1]: https://example.com/manual\n\n[^a]: A note.";
    const message: Message = { id: "a1", role: "assistant", content: text };
    const turn = (isLast: boolean) => (
      <AssistantTurn msg={message} displayMsg={message} idx={1} text={text} live={isLast} isGenerating={false} steps={[]}
        isLast={isLast} onRegenerate={ignore} onSwitchVersion={ignore} copiedIndex={null} copyToClipboard={ignore}
        settings={defaultSettings} totalVersions={1} currentVersionIndex={0} t={(key) => key} />
    );
    const { container, rerender } = render(turn(true));
    rerender(turn(false));
    expect(container.querySelector('a[href="https://example.com/manual"]')?.textContent).toBe("the manual");
    expect(container.textContent).not.toContain("[^a]");
  });

  it("is all there at once when it is not the last message any more, and stays there", () => {
    const text = `Start. ${"One more sentence. ".repeat(40)}The end.`;
    const turn = (written: string, live: boolean, isGenerating = live) => {
      const message: Message = { id: "a1", role: "assistant", content: written };
      return (
        <AssistantTurn msg={message} displayMsg={message} idx={1} text={written} live={live} isGenerating={isGenerating} steps={[]}
          isLast={live} onRegenerate={ignore} onSwitchVersion={ignore} copiedIndex={null} copyToClipboard={ignore}
          settings={defaultSettings} totalVersions={1} currentVersionIndex={0} t={(key) => key} />
      );
    };
    const { container, rerender } = render(turn("Start. ", true));
    rerender(turn(text, true, false));
    expect(container.textContent).not.toContain("The end.");
    rerender(turn(text, false));
    expect(container.textContent).toContain("The end.");
    rerender(turn(text, true, false));
    expect(container.textContent).toContain("The end.");
  });
});

describe("math marks in code", () => {
  const cases: [string, string][] = [
    ["inline code", `Use \`${PATTERN}\` here.`],
    ["inline code with two backticks", `Use \`\` \`${PATTERN} \`\` here.`],
    ["inline code over two lines", `Use \`a\n${PATTERN}\` here.`],
    ["a fence", `\`\`\`js\n${PATTERN}\n\`\`\``],
    ["a tilde fence", `~~~\n${PATTERN}\n~~~`],
    ["an indented block", `Text:\n\n    ${PATTERN}\n`],
    ["a fence inside a longer fence", `\`\`\`\`md\n\`\`\`js\nx\n\`\`\`\n${PATTERN}\n\`\`\`\``],
    ["a fence in a list", `1. Run:\n\n   \`\`\`\n   ${PATTERN}\n   \`\`\``],
    ["a fence in a quote", `> \`\`\`\n> ${PATTERN}\n> \`\`\``],
    ["a table cell", `| a |\n| - |\n| \`${PATTERN}\` |`],
  ];

  it.each(cases)("stay as written in %s", (_, source) => {
    for (const show of [settled, streamed]) {
      const root = show(source);
      expect(root.textContent).toContain(PATTERN);
      expect(formulas(root)).toEqual([]);
    }
  });

  it.each([
    ["a fence", `Try:\n\n\`\`\`js\n${PATTERN}`],
    ["a fence in a list", `1. Run:\n\n   \`\`\`\n   ${PATTERN}`],
    ["inline code", `Use \`${PATTERN}`],
    ["inline code over two lines", `First\nuse \`a\n${PATTERN}`],
    ["inline code after finished code", `Use \`a\` and \`\`${PATTERN}`],
  ])("stay as written in %s that is still being written", (_, source) => {
    const root = streamed(source);
    expect(root.textContent).toContain(PATTERN);
    expect(formulas(root)).toEqual([]);
  });

  it("are math again after a backtick that never closed", () => {
    expect(formulas(settled("A stray ` mark, then \\(x\\)."))).toEqual(["x"]);
  });
});

describe("math between TeX's own marks", () => {
  it("shows \\( \\) inline, also next to code", () => {
    const root = settled("Let \\(x_1 + 2\\) and `\\(y\\)` and **\\(z\\)**.");
    expect(formulas(root)).toEqual(["x_1 + 2", "z"]);
    expect(displayed(root)).toBe(0);
  });

  it.each([
    ["alone on its line", "\\[E = mc^2\\]"],
    ["right under a sentence", "The energy is\n\\[\nE = mc^2\n\\]\nas shown."],
    ["inside a sentence", "The energy \\[E = mc^2\\] is known."],
    ["in a list", "- Energy:\n  \\[\n  E = mc^2\n  \\]"],
    ["in a quote", "> \\[\n> E = mc^2\n> \\]"],
    ["while it streams", "Energy:\n\n\\[E = mc^2\\]"],
  ])("shows \\[ \\] as a block %s", (name, source) => {
    const root = (name.startsWith("while") ? streamed : settled)(source);
    expect(formulas(root)).toEqual(["E = mc^2"]);
    expect(displayed(root)).toBe(1);
  });

  it("keeps lines that look like a list, a quote or a rule in the formula", () => {
    const source = "Sum:\n\\[\nS = a\n+ b\n- c\n=\n> 1\n\\]\n\n- item";
    const root = settled(source);
    expect(formulas(root)).toEqual(["S = a\n+ b\n- c\n=\n> 1"]);
    expect(root.querySelectorAll("li")).toHaveLength(1);
    expect(blockStarts(source).map((start) => source.slice(start, start + 3))).toEqual(["Sum", "\\[\n", "- i"]);
  });

  it("keeps a row break with a height in the formula", () => {
    const rows = "\\begin{pmatrix} a \\\\[4pt] b \\end{pmatrix}";
    expect(formulas(settled(`\\[${rows}\\]`))).toEqual([rows]);
    expect(formulas(settled(`$$\n${rows}\n$$`))).toEqual([rows]);
  });

  it("keeps a formula over several lines in its place in the sentence", () => {
    const root = settled("Let\n\\(a +\nb\\) and \\[c\nd\\] be\n**positive**.\n\n> Then \\(e\n> = f\\).");
    expect(formulas(root)).toEqual(["a +\nb", "c\nd", "e\n= f"]);
    expect(root.querySelector("strong")?.textContent).toBe("positive");
    expect(root.querySelector("blockquote")?.textContent).toContain("Then ");
  });

  it("keeps a number and a word in \\( \\) as math, though dollars around them mean money", () => {
    expect(formulas(settled("\\(5 apples\\)"))).toEqual(["5 apples"]);
    expect(settled("It costs $5 and $10.").textContent).toBe("It costs $5 and $10.");
  });

  it("leaves an open mark, an empty pair and an escaped backslash as text", () => {
    expect(settled("Open \\(x + 1").textContent).toBe("Open (x + 1");
    expect(settled("Empty \\(\\) pair").textContent).toBe("Empty () pair");
    expect(settled("Path C:\\\\(x\\\\)").textContent).toBe("Path C:\\(x\\)");
    const root = settled("\\[ never closed\n\n- one\n- two");
    expect(root.querySelectorAll("li")).toHaveLength(2);
  });

  it("stays fast on many open marks", () => {
    const started = performance.now();
    settled("\\(\\[".repeat(5000));
    settled("\\[\n".repeat(2000));
    expect(performance.now() - started).toBeLessThan(5000);
  });
});

describe("characters nobody can see", () => {
  it("are dropped, and the rest of the text stays", () => {
    expect(withoutControlChars("Bell\u0007 and \u001b[31mred\tkept\nline \u0085end")).toBe("Bell and [31mred\tkept\nline end");
  });

  it("leaves the replacement character, which a reply may be about", () => {
    expect(withoutControlChars("The \uFFFD sign")).toBe("The \uFFFD sign");
  });
});

describe("picture tokens in code", () => {
  const token = "{image}img_1|Title{image}";
  const mixed = "![](https://a.example/x.png)|Title";

  it.each([
    `\`\`\`\n${token}\n${mixed}\n\`\`\``,
    `Write \`${token}\` to place it.`,
  ])("stay as written: %s", (source) => {
    expect(withImageTokens(source)).toBe(source);
    expect(withImageTokens(source, true)).toBe(source);
  });

  it("are still placed around code", () => {
    expect(withImageTokens(`\`${token}\`\n\n${token}`)).toBe(`\`${token}\`\n\n\n\n![Title](<img_1> "Title")\n\n`);
  });

  it("stay as written in code still being written", () => {
    expect(withImageTokens("```\n{image}img_1", true)).toBe("```\n{image}img_1");
  });
});

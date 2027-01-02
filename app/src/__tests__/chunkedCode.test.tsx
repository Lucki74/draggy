// @vitest-environment jsdom
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import SyntaxHighlighter from "react-syntax-highlighter/dist/esm/prism-async";
import { CodeBlock } from "../chat/CodeBlock";
import { SYNTAX_THEME } from "../chat/syntaxTheme";

/** Long finished code gets its colours a chunk at a time. Its text is all there from the start,
 * and once coloured it has the very elements the highlighter would have made in one go. */

interface Entry {
  target: Element;
  isIntersecting: boolean;
  boundingClientRect: { top: number; bottom: number; height: number };
  rootBounds: { top: number; bottom: number };
}

let watched: Set<Element>;
let notify: (entries: Entry[]) => void;
let options: IntersectionObserverInit | undefined;

class FakeObserver {
  constructor(received: (entries: Entry[]) => void, given?: IntersectionObserverInit) {
    notify = received;
    options = given;
  }
  observe(node: Element) {
    watched.add(node);
  }
  unobserve(node: Element) {
    watched.delete(node);
  }
  disconnect() {}
}

const scrollTo = (target: Element, isIntersecting = true) =>
  act(async () =>
    notify([{ target, isIntersecting, boundingClientRect: { top: 0, bottom: 800, height: 800 }, rootBounds: { top: -600, bottom: 1400 } }]),
  );

const chunksIn = (container: HTMLElement) => [...container.querySelectorAll<HTMLElement>("[data-code-chunk]")];
const isColoured = (chunk: HTMLElement) => chunk.dataset.codeChunk === "coloured";
const codeOf = (container: HTMLElement) => container.querySelector("code") as HTMLElement;

/** What the block looks like without the chunk boxes, which is what it looked like before there were any. */
function withoutChunks(container: HTMLElement): string {
  const copy = codeOf(container).cloneNode(true) as HTMLElement;
  for (const chunk of copy.querySelectorAll("[data-code-chunk]")) chunk.replaceWith(...chunk.childNodes);
  copy.normalize();
  return copy.innerHTML;
}

const lines = (count: number) => Array.from({ length: count }, (_, index) => `const step${index} = ${index}; // step`).join("\n");

/** Every language, some 300 files. A busy computer needs longer for them than the usual limit. */
beforeAll(async () => {
  await (SyntaxHighlighter as unknown as { preload: () => Promise<unknown> }).preload();
}, 60_000);

beforeEach(() => {
  watched = new Set();
  options = undefined;
  vi.stubGlobal("IntersectionObserver", FakeObserver);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  Reflect.deleteProperty(navigator, "clipboard");
});

describe("short code", () => {
  it("is coloured whole and watches nothing, up to 120 lines", () => {
    const { container } = render(<CodeBlock language="typescript" value={lines(120)} />);
    expect(chunksIn(container)).toHaveLength(0);
    expect(container.querySelectorAll("code .token").length).toBeGreaterThan(120);
    expect(watched.size).toBe(0);
  });
});

describe("long code", () => {
  it("colours only its two ends at first, with all of its text on the page", () => {
    const value = lines(400);
    const { container } = render(<CodeBlock language="typescript" value={value} />);
    expect(chunksIn(container).map(isColoured)).toEqual([true, ...Array(8).fill(false), true]);
    expect(codeOf(container).textContent).toBe(value);
    expect(watched.size).toBe(8);
  });

  it("colours a chunk that comes near, keeps it coloured and stops watching it", async () => {
    const value = lines(400);
    const { container } = render(<CodeBlock language="typescript" value={value} />);
    const chunk = chunksIn(container)[4];
    await scrollTo(chunk, false);
    expect(isColoured(chunk)).toBe(false);

    await scrollTo(chunk);
    expect(chunksIn(container).map(isColoured).indexOf(true, 1)).toBe(4);
    expect(watched.has(chunk)).toBe(false);
    expect(codeOf(container).textContent).toBe(value);
  });

  it("looks ahead inside the box that scrolls the chat", () => {
    const { container } = render(
      <div data-scroller>
        <CodeBlock language="typescript" value={lines(400)} />
      </div>,
    );
    expect(options).toEqual({ root: container.firstElementChild, rootMargin: "600px" });
  });

  it("colours what is on screen before the first paint", () => {
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      const index = [...document.querySelectorAll("[data-code-chunk]")].indexOf(this);
      return { top: index * 800 - 2400, bottom: index * 800 - 1600 } as DOMRect;
    });
    vi.stubGlobal("innerHeight", 900);
    const { container } = render(<CodeBlock language="typescript" value={lines(400)} />);
    expect(chunksIn(container).flatMap((chunk, index) => (isColoured(chunk) ? [index] : []))).toEqual([0, 3, 4, 9]);
  });

  it("is coloured whole where there is no IntersectionObserver", () => {
    vi.stubGlobal("IntersectionObserver", undefined);
    const { container } = render(<CodeBlock language="typescript" value={lines(400)} />);
    expect(chunksIn(container).every(isColoured)).toBe(true);
  });

  it("copies all of the code, coloured or not", async () => {
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const value = lines(400);
    const { container } = render(<CodeBlock language="typescript" value={value} />);
    await act(async () => fireEvent.click(screen.getByText("Copy")));
    expect(writeText).toHaveBeenCalledWith(value);
    expect(chunksIn(container).filter(isColoured)).toHaveLength(2);
  });
});

describe("colours across chunks", () => {
  const middle = Array.from({ length: 200 }, (_, index) => `  const inside${index} = "text"`).join("\n");
  const cases: [string, string, string][] = [
    ["a block comment", "typescript", `const before = 1;\n/*\n${middle}\n*/\nconst after = 2;`],
    ["a template string", "typescript", `const text = \`\n${middle}\n\${before + 1}\`;\nconst after = 2;`],
    ["a docstring", "python", `def run():\n    """\n${middle}\n    """\n    return 1\n`],
    ["markup with a script", "markup", `<script>\n${middle}\n</script>\n<p class="a">text</p>`],
    ["plain text with empty lines", "text", `${"\n".repeat(90)}${middle}\n\n`],
  ];

  it.each(cases)("%s looks the same as when coloured in one go", async (_name, language, value) => {
    const { container } = render(<CodeBlock language={language} value={value} />);
    expect(codeOf(container).textContent).toBe(value);
    for (const chunk of [...watched]) await scrollTo(chunk);
    expect(chunksIn(container).every(isColoured)).toBe(true);

    const inOneGo = render(
      <SyntaxHighlighter language={language} PreTag="div" style={SYNTAX_THEME}>
        {value}
      </SyntaxHighlighter>,
    );
    expect(withoutChunks(container)).toBe(withoutChunks(inOneGo.container));
  });

  it("keeps a comment a comment in the chunk after the one that opens it", async () => {
    const { container } = render(<CodeBlock language="typescript" value={cases[0][2]} />);
    const second = chunksIn(container)[1];
    await scrollTo(second);
    expect([...second.children].every((line) => (line as HTMLElement).style.fontStyle === "italic")).toBe(true);
  });
});

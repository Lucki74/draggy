// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MARKDOWN_COMPONENTS } from "../chat/markdown";
import { closeOpenMarks } from "../chat/openMarks";
import StreamingMarkdown from "../chat/StreamingMarkdown";

/** A reply being written looks like what it will be: an open bold is bold, a half-written link shows its text. */

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("marks that are still open", () => {
  it.each([
    ["1. **The size of ", "1. **The size of** "],
    ["Some _quiet wor", "Some _quiet wor_"],
    ["***Both of", "***Both of***"],
    ["**Bold and *both", "**Bold and *both***"],
    ["***a** b", "***a** b*"],
    ["~~Gone ", "~~Gone~~ "],
    ["Run `npm run ", "Run `npm run` "],
    ["Use `-m` or `--mod", "Use `-m` or `--mod`"],
    ["**Run `npm *", "**Run `npm *`**"],
    ["**Title*", "**Title**"],
    ["\u8FD9\u662F**\u91CD\u70B9", "\u8FD9\u662F**\u91CD\u70B9**"],
    ["**\u2705 Done", "**\u2705 Done**"],
    ["> - **Nested ", "> - **Nested** "],
    ["| a | b |\n| - | - |\n| c | **bold ", "| a | b |\n| - | - |\n| c | **bold** "],
  ])("closes %j", (written, drawn) => {
    expect(closeOpenMarks(written)).toBe(drawn);
  });

  it.each([
    "2 * 3 and 4",
    "2*3 and 2**3 and",
    "* one\n* two",
    "snake_case and a_b",
    "about ~5 minutes",
    "all *.ts files",
    "a \\*plain star",
    "**done** and more",
    "**never closed\n\n",
    "```\n**code",
    "```md\n[a](b\n| a | b |",
    "    **indented code",
    "`a * b` is",
    "$a *b",
    "$a**",
    "$$\n\\sum_{i} **x",
    "\\(x **y",
    "It is a ` tick",
    "[n3] and [1, 2",
    "- [ ] task",
    "arr[i",
    "[Your name] here",
    "a | b",
    "| a | b |\nand text",
  ])("leaves %j as it is", (written) => {
    expect(closeOpenMarks(written)).toBe(written);
  });
});

describe("a reply being written", () => {
  const drawn = (source: string, streaming = true) =>
    render(<StreamingMarkdown source={source} streaming={streaming} animateOnMount={false} components={MARKDOWN_COMPONENTS} />).container;

  it.each(["See [the docs", "See [the docs](", "See [the docs](https://exam", 'See [the docs](https://example.org "Tit'])("shows the text of a link: %s", (written) => {
    const root = drawn(written);
    expect(root.textContent).toBe("See the docs");
    expect(root.querySelector("a")?.textContent).toBe("the docs");
    expect(root.querySelector("a")?.hasAttribute("href")).toBe(false);
  });

  it.each([
    ["| Check", 1],
    ["| Check | Com", 2],
    ["| Check | Command |", 2],
    ["| Check | Command |\n|", 2],
    ["| Check | Command |\n| --- | -", 2],
    ["- Item\n  | Check | Com", 2],
    ["Intro:\n| Check | Com", 2],
    ["> | Check | Com", 2],
  ])("draws a table from its first line: %j", (written, columns) => {
    const root = drawn(written);
    expect(root.querySelectorAll("th")).toHaveLength(columns);
    expect(root.textContent).not.toMatch(/[|-]/);
  });

  it.each(["Here: ![A ca", "Here: ![A cat]", "Here: ![A cat](https://exa"])("leaves a half-written picture out: %s", (written) => {
    expect(drawn(written).textContent?.trim()).toBe("Here:");
  });

  it("shows no bar before the first word of a table", () => {
    expect(drawn("Intro:\n| ").textContent?.trim()).toBe("Intro:");
  });

  it.each(["A **bold end", "A `code end", "A [link](https://e", "| a | b"])("shows what was written when the reply ends there: %s", (written) => {
    const view = render(<StreamingMarkdown source={written} streaming animateOnMount={false} />);
    expect(view.container.textContent).not.toBe(written);
    view.rerender(<StreamingMarkdown source={written} streaming={false} animateOnMount={false} />);
    expect(view.container.textContent).toBe(written);
  });

  it("keeps every element and word in place when the real mark comes", async () => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame", "performance", "setTimeout", "clearTimeout"] });
    const reply = [
      "1. **Alpha beta.** Gamma *delta epsilon* and `npm run test` or ~~old words~~ here.",
      "2. See [the **long** guide](https://example.org/a/rather/long/address) first.",
      "",
      "| Check | **Command** | Normal |",
      "| :-- | --- | --: |",
      "| Space | `df -h` | above |",
      "",
      "Last words. ",
    ].join("\n");
    const view = (length: number) => (
      <StreamingMarkdown source={reply.slice(0, length)} streaming animateOnMount components={MARKDOWN_COMPONENTS} />
    );
    const { container, rerender } = render(view(0));
    const texts = new Set<string>();
    const elements = new Map<string, Set<Element>>();
    for (let length = 2; length < reply.length + 80; length += 2) {
      rerender(view(length));
      for (let frame = 0; frame < 3; frame++) {
        await act(() => vi.advanceTimersByTime(16));
        texts.add(container.textContent ?? "");
        for (const one of container.querySelectorAll("strong, em, del, a, th, li, table, .stream-word")) {
          const word = one.textContent?.trim().split(" ")[0];
          if (!word) continue;
          const name = `${one.tagName} ${word}`;
          elements.set(name, (elements.get(name) ?? new Set()).add(one));
        }
      }
    }

    expect([...texts].filter((text) => /[*`~|[\]]|--|https/.test(text))).toEqual([]);
    expect([...elements].filter(([, found]) => found.size > 1).map(([name]) => name)).toEqual([]);
    expect(container.querySelector("a")?.getAttribute("href")).toBe("https://example.org/a/rather/long/address");
  });
});

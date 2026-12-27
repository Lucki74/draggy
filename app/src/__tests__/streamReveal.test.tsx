// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import { MAX_WORD_CHARS, advanceReveal, blockStarts, nextWordEnd, readOpenFence } from "../chat/streamReveal";
import StreamingMarkdown from "../chat/StreamingMarkdown";
import { SettledMarkdown } from "../chat/SettledMarkdown";
import { MARKDOWN_COMPONENTS } from "../chat/markdown";

/** A streamed reply is revealed a word at a time at an even pace, and only the block still
 * being written is rendered again. */

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("where the next word ends", () => {
  it("waits for a word still arriving at the end of a live stream", () => {
    expect(nextWordEnd("Hello wor", 0, true)).toBe(6);
    expect(nextWordEnd("Hello wor", 6, true)).toBe(6);
    expect(nextWordEnd("Hello wor", 6, false)).toBe(9);
    expect(nextWordEnd("Hello\nworld", 0, true)).toBe(6);
  });

  it("takes the spaces after a word with it", () => {
    expect(nextWordEnd("one   two", 0, true)).toBe(6);
  });

  it("shows a lone dash with the word after it", () => {
    expect(nextWordEnd("- one\n  - ", 6, true)).toBe(6);
    expect(nextWordEnd("- one\n  - tw", 6, true)).toBe(6);
    expect(nextWordEnd("- one\n  - two ", 6, true)).toBe(14);
    expect(nextWordEnd("- one\n  - ", 6, false)).toBe(10);
    expect(nextWordEnd("Title\n---\nText", 6, true)).toBe(10);
    expect(nextWordEnd("ten - two", 4, true)).toBe(6);
  });

  it("cuts a run with no space in it at the width", () => {
    expect(nextWordEnd("õ¢á".repeat(100), 0, true)).toBe(MAX_WORD_CHARS);
  });
});

describe("the pace of the reveal", () => {
  const burst = "one two three four five six seven eight nine ten ".repeat(6);

  it("spreads a burst over frames rather than showing it at once", () => {
    let state = { position: 0, budget: 0 };
    for (let frame = 0; frame < 6; frame++) state = advanceReveal(burst, state, 16, true);

    expect(state.position).toBeGreaterThan(0);
    expect(state.position).toBeLessThan(burst.length / 2);
  });

  it("only ever stops at the end of a word", () => {
    let state = { position: 0, budget: 0 };
    for (let frame = 0; frame < 30; frame++) {
      state = advanceReveal(burst, state, 16, true);
      expect(state.position === 0 || burst[state.position - 1] === " ").toBe(true);
    }
  });

  it("runs a fraction of a second behind, holding back only the word still arriving", () => {
    let state = { position: 0, budget: 0 };
    for (let elapsed = 0; elapsed < 250; elapsed += 16) state = advanceReveal(burst, state, 16, true);
    expect(state.position).toBeGreaterThan(burst.length / 3);

    for (let elapsed = 0; elapsed < 1200; elapsed += 16) state = advanceReveal(burst, state, 16, true);
    expect(burst.length - state.position).toBeLessThanOrEqual(MAX_WORD_CHARS);
  });

  it("saves nothing up while no word is ready, so a stall does not end in a burst", () => {
    const stalled = advanceReveal("Hello", { position: 0, budget: 0 }, 2000, true);
    expect(stalled).toEqual({ position: 0, budget: 0 });
  });

  it("shows what is left quickly once the stream has ended", () => {
    let state = { position: 0, budget: 0 };
    for (let elapsed = 0; elapsed < 350; elapsed += 16) state = advanceReveal(burst, state, 16, false);

    expect(state.position).toBe(burst.length);
  });
});

describe("splitting a reply into blocks", () => {
  const reply = [
    "# Title",
    "",
    "A paragraph.",
    "",
    "1. First",
    "",
    "   ```js",
    "   const a = 1;",
    "   ```",
    "",
    "2. Second",
    "",
    "| a | b |",
    "| - | - |",
    "| 1 | 2 |",
    "",
    "Last words",
  ].join("\n");

  it("keeps a list whole, code indented under an item included", () => {
    const starts = blockStarts(reply);
    const slices = starts.map((start, index) => reply.slice(start, starts[index + 1]));

    expect(slices).toHaveLength(5);
    expect(slices[2]).toContain("2. Second");
    expect(slices[2]).toContain("const a = 1;");
  });

  it("finds the same blocks when parsing only the end of a grown reply", () => {
    const half = reply.slice(0, reply.indexOf("| a |"));
    const earlier = { source: half, starts: blockStarts(half) };

    expect(blockStarts(reply, earlier)).toEqual(blockStarts(reply));
  });
});

describe("a code fence nobody has closed yet", () => {
  it("is read as code until its closing line arrives", () => {
    expect(readOpenFence("```ts title\nconst a = 1;\n")).toEqual({ language: "ts", code: "const a = 1;\n" });
    expect(readOpenFence("~~~\n```\n")).toEqual({ language: "", code: "```\n" });
    expect(readOpenFence("````md\n```\nstill code")?.code).toBe("```\nstill code");
    expect(readOpenFence("```ts\nconst a = 1;\n```")).toBeNull();
    expect(readOpenFence("```ts")).toBeNull();
    expect(readOpenFence("A paragraph.")).toBeNull();
  });

  it("splits a growing reply the same way as reading it whole", () => {
    const whole = "Intro\n\n```ts\nconst a = 1;\n\n# not a title\n\nconst b = 2;\n```\n\nAfter\n\n- one\n- two\n";
    let grown = { source: "", starts: blockStarts("") };
    for (let length = 1; length <= whole.length; length += 1) {
      const source = whole.slice(0, length);
      grown = { source, starts: blockStarts(source, grown) };
      expect(grown.starts, JSON.stringify(source)).toEqual(blockStarts(source));
    }
  });
});

describe("the streaming component", () => {
  it("shows one very long block in steps, without a span per word, and whole at the end", () => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame", "performance", "setTimeout", "clearTimeout"] });
    const long = "word ".repeat(10_000);
    const view = (source: string, streaming: boolean) => (
      <StreamingMarkdown source={source} streaming={streaming} animateOnMount components={MARKDOWN_COMPONENTS} />
    );
    const { container, rerender } = render(view(long, true));
    rerender(view(`${long}later`, true));
    expect(container.textContent).not.toContain("later");
    expect(container.querySelector(".stream-word")).toBeNull();

    act(() => void vi.advanceTimersByTime(200));
    expect(container.textContent).toContain("later");

    // A new block after it leaves the long one on screen.
    const twoBlocks = `${long}later\n\nA short paragraph follows.`;
    rerender(view(twoBlocks, true));
    act(() => void vi.advanceTimersByTime(200));
    expect(container.textContent).toContain("later");

    rerender(view(`${twoBlocks} The end.`, false));
    act(() => void vi.advanceTimersByTime(1000));
    expect(container.textContent).toContain("The end.");
  });

  it("keeps up with a very long code block while it is written", () => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame", "performance", "setTimeout", "clearTimeout"] });
    const code = `\`\`\`text\n${"0123456789\n".repeat(20_000)}`;
    const { container, rerender } = render(<StreamingMarkdown source={code} streaming animateOnMount={false} />);
    rerender(<StreamingMarkdown source={`${code}later\n`} streaming animateOnMount={false} />);
    act(() => void vi.advanceTimersByTime(300));
    expect(container.textContent).toContain("later");
  });

  const frames = (ms: number) => act(() => vi.advanceTimersByTime(ms));

  it("reveals a live reply a word at a time, then all of it once the reply ends", async () => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame", "performance", "setTimeout", "clearTimeout"] });
    const text = "Memory decides what fits on the card you pick. ".repeat(4);

    const { container, rerender } = render(
      <StreamingMarkdown source={text} streaming animateOnMount />,
    );
    expect(container.textContent).toBe("");

    await frames(150);
    const partway = container.textContent ?? "";
    expect(partway.length).toBeGreaterThan(0);
    expect(partway.length).toBeLessThan(text.trim().length);
    expect(text.startsWith(partway)).toBe(true);

    rerender(<StreamingMarkdown source={text} streaming={false} animateOnMount />);
    await frames(1500);

    expect(container.textContent).toBe(text.trim());
  });

  it("leaves citation markers whole while words fade in", async () => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame", "performance", "setTimeout", "clearTimeout"] });
    const text = "## Sources\n\n- [n1] ILO, *Jobs* - https://www.ilo.org/x\n- [n5], [n8] WHO - https://www.who.int/y";

    const { container } = render(
      <StreamingMarkdown source={text} streaming animateOnMount components={MARKDOWN_COMPONENTS} />,
    );
    await frames(1500);

    expect(container.textContent).not.toContain("[object Object]");
    expect(container.textContent).toContain("[n5], [n8] WHO");
  });

  it("shows a finished reply as it is", () => {
    const { container } = render(
      <StreamingMarkdown source={"Already **written**."} streaming={false} animateOnMount={false} />,
    );

    expect(container.textContent).toBe("Already written.");
    expect(container.querySelector("strong")?.textContent).toBe("written");
  });

  it("carries on from where it was when the text grows", async () => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame", "performance", "setTimeout", "clearTimeout"] });
    const first = "The first sentence is here. ";

    const { container, rerender } = render(
      <StreamingMarkdown source={first} streaming animateOnMount />,
    );
    await frames(1500);
    expect(container.textContent).toBe(first.trim());

    rerender(<StreamingMarkdown source={`${first}And more follows. `} streaming animateOnMount />);
    await frames(20);

    expect(container.textContent?.startsWith(first.trim())).toBe(true);
  });

  it("shows an open code block line for line as it looks once closed", () => {
    const code = Array.from({ length: 95 }, (_, line) => `const value${line} = ${line};`).join("\n");
    const open = render(<StreamingMarkdown source={`\`\`\`ts\n${code}\n`} streaming animateOnMount={false} />);
    const shown = open.container.querySelector("code")?.textContent;
    open.rerender(<StreamingMarkdown source={`\`\`\`ts\n${code}\n\`\`\``} streaming={false} animateOnMount={false} />);

    expect(shown).toBe(code);
    expect(open.container.querySelector("code")?.textContent).toBe(code);
  });

  it("ends as the same page as a reply that never streamed", async () => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame", "performance", "setTimeout", "clearTimeout"] });
    const reply = "# Title\n\nSome **bold** text.\n\n- one\n- two\n\n| a | b |\n| - | - |\n| 1 | 2 |\n\nLast `words`.";
    const live = render(<StreamingMarkdown source="# Ti" streaming animateOnMount />);
    for (let length = 10; length < reply.length; length += 10) {
      live.rerender(<StreamingMarkdown source={reply.slice(0, length)} streaming animateOnMount />);
      await frames(60);
    }
    live.rerender(<StreamingMarkdown source={reply} streaming={false} animateOnMount />);
    await frames(2000);
    for (const word of live.container.querySelectorAll(".stream-word")) word.replaceWith(...word.childNodes);
    const settled = render(<SettledMarkdown source={reply} />);

    const markup = (container: HTMLElement) => container.innerHTML.replace(/>\s+</g, "><");
    expect(markup(live.container)).toBe(markup(settled.container));
  });

  /** Streams a reply a few letters at a time and calls back after every frame. */
  const stream = async (reply: string, look: (container: HTMLElement) => void) => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame", "performance", "setTimeout", "clearTimeout"] });
    const view = (length: number) => <StreamingMarkdown source={reply.slice(0, length)} streaming animateOnMount />;
    const { container, rerender } = render(view(0));
    for (let length = 3; length < reply.length + 60; length += 3) {
      rerender(view(length));
      for (let frame = 0; frame < 3; frame++) {
        await frames(16);
        look(container);
      }
    }
  };

  // Text further down can move words into another element, and a new element starts its fade over.
  it.each([
    ["a list that gets space between its items", "- Alpha beta\n\n- Gamma delta\n\n- Epsilon zeta. "],
    ["a table's header", "| Alpha | Beta |\n| --- | --- |\n| Gamma | Delta |\n\nEpsilon zeta. "],
    ["a table right under a line", "Alpha beta:\n| Gamma | Delta |\n| --- | --- |\n| Epsilon | Zeta |\n\n"],
    ["bold text over two lines", "Alpha\nbeta **gamma delta** epsilon zeta. "],
    ["marks written with a backslash", "Alpha\nbeta\\* gamma\\_ delta\n\nEpsilon zeta. "],
  ])("fades each word in once: %s", async (_, reply) => {
    const faded = new Map<string, Set<Element>>();
    await stream(reply, (container) => {
      for (const word of container.querySelectorAll(".stream-word")) {
        const name = word.textContent?.replace(/[\W_]/g, "") ?? "";
        if (name) faded.set(name, (faded.get(name) ?? new Set()).add(word));
      }
    });

    expect([...faded.keys()].map((word) => word.toLowerCase())).toEqual(["alpha", "beta", "gamma", "delta", "epsilon", "zeta"]);
    expect([...faded].filter(([, elements]) => elements.size > 1).map(([word]) => word)).toEqual([]);
  });

  it.each(["- Alpha\n  - beta gamma\n", "> Alpha\n> - beta gamma\n"])("never shows the line above a new list as a heading", async (reply) => {
    const headings = new Set<string>();
    await stream(reply, (container) => container.querySelectorAll("h1, h2").forEach((title) => headings.add(title.outerHTML)));

    expect([...headings]).toEqual([]);
  });

  it("asks for no more frames once everything is shown", async () => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame", "performance", "setTimeout", "clearTimeout"] });
    render(<StreamingMarkdown source="All of it. " streaming animateOnMount />);
    await frames(3000);

    expect(vi.getTimerCount()).toBe(0);
  });

  it("keeps the ember caret on the line being written, and drops it when the reply ends", () => {
    const source = "First paragraph.\n\nSecond **one** here.";
    const { container, rerender } = render(
      <StreamingMarkdown source={source} streaming animateOnMount={false} />,
    );

    const carets = container.querySelectorAll(".ember-caret");
    expect(carets).toHaveLength(1);
    expect(carets[0].parentElement?.tagName).toBe("P");
    expect(container.querySelectorAll(".stream-word").length).toBeGreaterThan(0);
    expect(carets[0].parentElement?.textContent).toBe("Second one here.");

    rerender(<StreamingMarkdown source={source} streaming={false} animateOnMount={false} />);
    expect(container.querySelectorAll(".ember-caret")).toHaveLength(0);
  });

  it("never puts the caret inside a void element such as a trailing line break", () => {
    for (const source of ["Hello there<br>", "Hello there  \n", "Hello\n\n---", "Hi ![x](a.png)"]) {
      expect(() =>
        render(<StreamingMarkdown source={source} streaming animateOnMount={false} />),
      ).not.toThrow();
      cleanup();
    }
  });
});

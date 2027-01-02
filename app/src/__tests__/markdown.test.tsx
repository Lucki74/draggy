// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { setUiLanguage } from "../i18n";
import ReactMarkdown from "react-markdown";
import {
  DOCUMENT_REMARK_PLUGINS,
  MARKDOWN_COMPONENTS,
  REHYPE_PLUGINS,
  REMARK_PLUGINS,
} from "../chat/markdown";

const css = readFileSync(join(__dirname, "..", "index.css"), "utf8");

/** Exercises markdown rendering: GitHub alert callouts, document remark plugins, and sanitization. */

afterEach(() => {
  cleanup();
});

describe("Markdown alert callouts", () => {
  it("renders a WARNING callout with title and stripped marker", () => {
    const md = "> [!WARNING]\n> Install from official sources only.";
    render(
      <ReactMarkdown
        remarkPlugins={DOCUMENT_REMARK_PLUGINS}
        rehypePlugins={REHYPE_PLUGINS}
        components={MARKDOWN_COMPONENTS}
      >
        {md}
      </ReactMarkdown>,
    );

    expect(screen.getByText("Warning")).toBeTruthy();
    expect(screen.getByText("Install from official sources only.")).toBeTruthy();
    expect(screen.queryByText(/\[!WARNING\]/)).toBeNull();
  });

  it("writes a callout's title in the language of the interface", () => {
    setUiLanguage("fr");
    render(
      <ReactMarkdown remarkPlugins={DOCUMENT_REMARK_PLUGINS} rehypePlugins={REHYPE_PLUGINS} components={MARKDOWN_COMPONENTS}>
        {"> [!WARNING]\n> Pas de panique."}
      </ReactMarkdown>,
    );
    setUiLanguage("en");
    expect(screen.getByText("Avertissement")).toBeTruthy();
  });

  it("renders NOTE, TIP, IMPORTANT, and CAUTION callouts", () => {
    const alerts = [
      { text: "> [!NOTE]\n> Notable info.", label: "Note" },
      { text: "> [!TIP]\n> Pro tip.", label: "Tip" },
      { text: "> [!IMPORTANT]\n> Important details.", label: "Important" },
      { text: "> [!CAUTION]\n> Watch out.", label: "Caution" },
    ];

    for (const alert of alerts) {
      const { unmount } = render(
        <ReactMarkdown
          remarkPlugins={DOCUMENT_REMARK_PLUGINS}
          rehypePlugins={REHYPE_PLUGINS}
          components={MARKDOWN_COMPONENTS}
        >
          {alert.text}
        </ReactMarkdown>,
      );

      expect(screen.getByText(alert.label)).toBeTruthy();
      unmount();
    }
  });

  it("starts a callout's text without the line break that ended its marker", () => {
    const { container } = render(
      <ReactMarkdown remarkPlugins={REMARK_PLUGINS} rehypePlugins={REHYPE_PLUGINS} components={MARKDOWN_COMPONENTS}>
        {"> [!TIP]\n> First line.\n> Second line."}
      </ReactMarkdown>,
    );

    expect(screen.getByText(/First line\./).firstChild?.nodeName).toBe("#text");
    expect(container.querySelectorAll("br")).toHaveLength(1);
  });

  it("renders ordinary blockquotes as blockquote elements without alert headers", () => {
    const md = "> Simple cited quote.";
    const { container } = render(
      <ReactMarkdown
        remarkPlugins={DOCUMENT_REMARK_PLUGINS}
        rehypePlugins={REHYPE_PLUGINS}
        components={MARKDOWN_COMPONENTS}
      >
        {md}
      </ReactMarkdown>,
    );

    expect(container.querySelector("blockquote")).toBeTruthy();
    expect(screen.queryByText("Warning")).toBeNull();
    expect(screen.queryByText("Note")).toBeNull();
  });
});

describe("Code in a reply", () => {
  const show = (md: string) =>
    render(
      <ReactMarkdown remarkPlugins={REMARK_PLUGINS} rehypePlugins={REHYPE_PLUGINS} components={MARKDOWN_COMPONENTS}>
        {md}
      </ReactMarkdown>,
    ).container;
  const blocks = (root: HTMLElement) => [...root.querySelectorAll<HTMLElement>("[data-code]")];

  it("makes a fence with no language and an indented block a code block that copies its text and scrolls inside the column", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const root = show("```\nnpm ci\nnpm run check\n```\n\nThen:\n\n    cargo test\n    cargo fmt");

    const found = blocks(root);
    expect(found.map((block) => block.dataset.code)).toEqual(["text", "text"]);
    for (const block of found) {
      expect(block.className).toContain("max-w-full");
      expect(block.querySelector<HTMLElement>(":scope > div:last-child")?.style.overflowX).toBe("auto");
    }
    expect(root.querySelector("code:not([data-code] code)")).toBeNull();

    fireEvent.click(within(found[0]).getByText("Copy"));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("npm ci\nnpm run check"));
    fireEvent.click(within(found[1]).getByText("Copy"));
    await waitFor(() => expect(writeText).toHaveBeenLastCalledWith("cargo test\ncargo fmt"));
  });

  it("keeps a fence with a language, an empty fence and one inside a list as code blocks", () => {
    const root = show("```ts\nconst a = 1;\n```\n\n```\n```\n\n1. Run:\n\n   ```\n   npm ci\n   ```");
    expect(blocks(root).map((block) => block.dataset.code)).toEqual(["typescript", "text", "text"]);
  });

  it("keeps inline code inline, long or short, with no copy button", () => {
    const root = show(`Run \`npm run check\` or \`${"x".repeat(300)}\` first.`);
    expect(blocks(root)).toEqual([]);
    const pills = [...root.querySelectorAll("p > code")];
    expect(pills).toHaveLength(2);
    for (const pill of pills) expect(pill.className).toContain("bg-surface-raised");
    expect(screen.queryByText("Copy")).toBeNull();
  });

  it.each([
    ["html", "html"],
    ["HTML", "html"],
    ["svg", "svg"],
    ["xml", "xml"],
    ["ts", "typescript"],
  ])("names a %s fence %s and colours it", async (written, label) => {
    const root = show(`\`\`\`${written}\n<b title="x">y</b>\n\`\`\``);
    expect(blocks(root).map((block) => block.dataset.code)).toEqual([label]);
    expect(within(root).getByText(label)).toBeTruthy();
    await waitFor(() => expect(root.querySelectorAll("code span").length).toBeGreaterThan(2));
  });

  it("starts the first line of a block where the others start, since the padding of inline code stays out of it", () => {
    const [, inline] = /^(\.markdown-body :not\(pre\) > code.*) \{$/m.exec(css) ?? [];
    expect(inline).toBeTruthy();
    const root = show("Run `npm ci`:\n\n```html\n<div>\n</div>\n```\n\n```\nplain\n```");
    root.classList.add("markdown-body");
    expect([...root.querySelectorAll(inline)].map((code) => code.textContent)).toEqual(["npm ci"]);
  });

  it("shows a fence still being written as a code block", () => {
    const root = show("Copy this:\n\n```\nnpm ci\nnpm run");
    expect(blocks(root).map((block) => block.dataset.code)).toEqual(["text"]);
    expect(root.querySelector("code:not([data-code] code)")).toBeNull();
  });
});

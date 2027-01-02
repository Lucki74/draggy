// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render } from "@testing-library/react";
import ReactMarkdown from "react-markdown";
import { chatToHtml } from "../chat/transcriptExport";
import { MARKDOWN_COMPONENTS, REHYPE_PLUGINS, REMARK_PLUGINS } from "../chat/markdown";

/** Words in a table stay whole, and only what is no word may break. */

const PATH = "/home/sam/Projects/garden/src/components/Calendar.tsx";
const LINK = "https://example.org/a/very/long/way/to/one/page?with=words";
const WORDS = ["Rechtsschutzversicherungsgesellschaften", "Donaudampfschifffahrtsgesellschaftskapitän,", "Kraftfahrzeug-Haftpflichtversicherung.", "достопримечательностями-путешествия"];
const TABLE = ["| Price | File |", "| --- | --- |", ...WORDS.map((word) => `| ${word} | 1 |`), `| one | see ${PATH} |`, `| \`${PATH}\` | ${LINK} |`].join("\n");

const inChat = () => {
  const sheet = document.head.appendChild(document.createElement("style"));
  // What Tailwind fills in says nothing about words.
  sheet.textContent = readFileSync("src/index.css", "utf8").match(/^\.markdown-body[^{}]*\{[^{}]*(?:overflow-wrap|display)[^{}]*\}/gm)!.join("\n");
  const { container } = render(
    <div className="markdown-body" style={{ overflowWrap: "anywhere" }}>
      <ReactMarkdown remarkPlugins={REMARK_PLUGINS} rehypePlugins={REHYPE_PLUGINS} components={MARKDOWN_COMPONENTS}>
        {TABLE}
      </ReactMarkdown>
    </div>,
  );
  return container;
};
const inExport = () => {
  document.documentElement.innerHTML = chatToHtml({ id: "c", title: "A chat", messages: [{ id: "m", role: "assistant", content: TABLE }], updatedAt: 0, isGenerating: false });
  return document.body;
};

afterEach(() => {
  cleanup();
  document.documentElement.innerHTML = "";
});

describe.each([
  ["a chat", inChat],
  ["an exported chat", inExport],
])("a table in %s", (_, draw) => {
  const wrap = (element: Element) => getComputedStyle(element).getPropertyValue("overflow-wrap");

  it("keeps every word whole", () => {
    const cells = [...draw().querySelectorAll("th, td")];
    expect(cells).toHaveLength(6 + 2 * WORDS.length);
    expect(new Set(cells.map(wrap))).toEqual(new Set(["break-word"]));
    for (const word of WORDS) expect(cells.find((cell) => cell.textContent === word)!.querySelector(".long-word")).toBeNull();
  });

  it("may break a path and an address, and nothing beside them", () => {
    const marked = [...draw().querySelectorAll(".long-word")];
    expect(marked.map((part) => part.textContent)).toEqual([PATH, PATH, LINK]);
    expect(new Set(marked.map(wrap))).toEqual(new Set(["anywhere"]));
  });

  it("keeps the ground of a path in code behind every line of it", () => {
    expect(getComputedStyle(draw().querySelector("td code")!).display).toBe("inline-block");
  });
});

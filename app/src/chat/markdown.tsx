/* Shared plugin lists and component maps, not a hot-reloaded component module. */
/* eslint-disable react-refresh/only-export-components */
import React from "react";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import remarkBreaks from "remark-breaks";
import rehypeKatex from "rehype-katex";
import rehypeRaw from "rehype-raw";
import rehypeSanitize, { defaultSchema } from "rehype-sanitize";
import { visit } from "unist-util-visit";
import type { Node as UnistNode, Parent as UnistParent } from "unist";
import { MarkdownBlockquote } from "./MarkdownAlert";
import { MarkdownCode, MarkdownPre } from "./CodeBlock";
import { CiteChip } from "./CiteChip";
import { AnswerImage } from "./AnswerImage";
import { rehypeSafeStyle } from "./safeCss";
import { HtmlPre } from "./HtmlBlock";
import { remarkRawHtml } from "./rawHtml";
import { remarkTexMath, remarkUnfinishedCode } from "./texMath";

/** How a reply is rendered. rehypeSanitize sits between rehypeRaw and the page, and that order
 * is all that stops HTML a model wrote from running. */

interface InlineMathNode extends UnistNode {
  value: string;
}

function remarkFixCurrencyMath() {
  return (tree: UnistNode) => {
    visit(
      tree,
      "inlineMath",
      (node: InlineMathNode, index, parent: UnistParent | undefined) => {
        if (typeof index !== "number" || !parent) return;
        const val = node.value;
        if (
          /^\d/.test(val) &&
          val.includes(" ") &&
          !/[\\^_=+\-*/<>|(){}[\]]/.test(val)
        ) {
          parent.children[index] = {
            type: "text",
            value: `$${val}$`,
          } as UnistNode;
        }
      },
    );
  };
}

export const DOCUMENT_REMARK_PLUGINS = [
  remarkGfm,
  remarkMath,
  remarkFixCurrencyMath,
];

export const REMARK_PLUGINS = [
  remarkGfm,
  remarkMath,
  remarkFixCurrencyMath,
  remarkTexMath,
  remarkBreaks,
];

/** For a finished reply, or a finished block of one. */
export const REPLY_REMARK_PLUGINS = [...REMARK_PLUGINS, remarkRawHtml];

/** For the block still being written, where a code span or a tag may not be closed yet. */
export const UNFINISHED_REMARK_PLUGINS = [...REMARK_PLUGINS, remarkUnfinishedCode, () => remarkRawHtml({ unfinished: true })];

const SANITIZE_SCHEMA = {
  ...defaultSchema,
  // A <source> picks its own address, past the image component that waits for a click.
  tagNames: defaultSchema.tagNames?.filter((name) => name !== "picture" && name !== "source"),
  attributes: {
    ...defaultSchema.attributes,
    // Only what the plugins write: any other class would be one of the app's own. No space, or one could hide behind a language.
    code: [["className", /^language-\S+$/, "math-inline", "math-display"]],
    div: [...(defaultSchema.attributes?.div ?? []), ["className", "math-display"]],
    span: [["className", "math-inline", "math-display"]],
    "*": [...(defaultSchema.attributes?.["*"] ?? []), "style", "align"],
  },
  protocols: {
    ...defaultSchema.protocols,
    src: [...(defaultSchema.protocols?.src ?? []), "data", "blob", "draggy", "app", "https", "http"],
  },
};

interface HastText extends UnistNode {
  value: string;
}
interface HastElement extends UnistParent {
  tagName?: string;
  properties?: { className?: string[] };
}

// Only note ids become chips: a bare [1] may be a footnote or an array index.
const CITE_MARK = /\[(n\d+)\]/g;
const NO_CITE = new Set(["code", "pre", "a"]);

/** Wraps "[n3]" and "[2]" in a draggy-cite element. Without a research run the chip prints the text back. */
function rehypeCitations() {
  return (tree: UnistNode) => {
    visit(tree, "text", (node: HastText, index, parent: UnistParent | undefined) => {
      if (typeof index !== "number" || !parent || !node.value.includes("[")) return;
      const host = parent as HastElement;
      if (host.tagName && (NO_CITE.has(host.tagName) || host.properties?.className?.includes("katex"))) return;
      const pieces: UnistNode[] = [];
      let last = 0;
      for (const match of node.value.matchAll(CITE_MARK)) {
        if (match.index > last) pieces.push({ type: "text", value: node.value.slice(last, match.index) } as HastText);
        pieces.push({
          type: "element",
          tagName: "draggy-cite",
          properties: {},
          children: [{ type: "text", value: match[0] }],
        } as UnistNode);
        last = match.index + match[0].length;
      }
      if (pieces.length === 0) return;
      if (last < node.value.length) pieces.push({ type: "text", value: node.value.slice(last) } as HastText);
      parent.children.splice(index, 1, ...pieces);
      return index + pieces.length;
    });
  };
}

export const REHYPE_PLUGINS = [
  rehypeRaw,
  [rehypeSanitize, SANITIZE_SCHEMA],
  rehypeSafeStyle,
  rehypeKatex,
  rehypeCitations,
] as never;

/** For plain Markdown without the chat's code blocks. A web picture still waits for a click. */
export const PLAIN_COMPONENTS = { img: AnswerImage };

/** Markdown rendered inside a line of prose, where a paragraph would break it. */
export const INLINE_COMPONENTS = {
  ...PLAIN_COMPONENTS,
  p: (props: React.HTMLAttributes<HTMLElement>) => <span {...props} />,
};

export const MARKDOWN_COMPONENTS = {
  pre: MarkdownPre,
  code: MarkdownCode,
  blockquote: MarkdownBlockquote,
  "draggy-cite": CiteChip,
  img: AnswerImage,
};

/** For a reply, where an HTML block is drawn. Files and release notes show theirs as code. */
export const REPLY_COMPONENTS = { ...MARKDOWN_COMPONENTS, pre: HtmlPre };

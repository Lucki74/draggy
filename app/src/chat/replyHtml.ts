import { createElement } from "react";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import ReactMarkdown from "react-markdown";
import { copyText, withoutControlChars } from "../utils";
import { withImageTokens } from "./AnswerImage";
import { REHYPE_PLUGINS, REMARK_PLUGINS } from "./markdown";
import { MarkdownBlockquote } from "./MarkdownAlert";
import { toPasteHtml } from "./pasteHtml";

/** A whole reply as HTML for a paste. It is drawn again from its Markdown, since the one on screen may
 * still be appearing and shows some code as pictures. */
export function replyHtml(text: string): string {
  // A document of its own loads no pictures. react-dom/server would do too, but the phone's page would have to carry it.
  const holder = document.implementation.createHTMLDocument("").createElement("div");
  const root = createRoot(holder);
  flushSync(() =>
    root.render(
      createElement(
        ReactMarkdown,
        { remarkPlugins: REMARK_PLUGINS, rehypePlugins: REHYPE_PLUGINS, components: { blockquote: MarkdownBlockquote } },
        withImageTokens(withoutControlChars(text)),
      ),
    ),
  );
  const html = toPasteHtml(holder);
  root.unmount();
  return html;
}

/** Copies a reply as Markdown, with HTML beside it for e-mail and documents. */
export const copyReply = (text: string) => copyText(text, replyHtml(text));

import { escapeHtml } from "../utils";
import { formulaHtml } from "./pasteFormula";

/** What a copied reply is in an e-mail or a document: plain HTML, without the app's colours, buttons
 * and hidden text. */

const SKIPPED_TAGS = new Set(["BUTTON", "SCRIPT", "STYLE", "svg", "SVG", "INPUT"]);

export const isSkipped = (element: Element) =>
  SKIPPED_TAGS.has(element.tagName) ||
  element.hasAttribute("data-copy-skip") ||
  element.getAttribute("aria-hidden") === "true" ||
  element.getAttribute("role") === "tooltip";

/** Text of an element, leaving out what is skipped, such as a code block's header. */
export function plainText(node: Node): string {
  if (node.nodeType === Node.TEXT_NODE) return node.textContent ?? "";
  if (node.nodeType !== Node.ELEMENT_NODE && node.nodeType !== Node.DOCUMENT_FRAGMENT_NODE) return "";
  if (node instanceof Element && isSkipped(node)) return "";
  return [...node.childNodes].map(plainText).join("");
}

export const codeHtml = (code: string) => `<pre><code>${escapeHtml(code)}</code></pre>`;

const KEPT_TAGS = new Set(
  "P H1 H2 H3 H4 H5 H6 UL LI STRONG B EM I DEL S U SUB SUP BLOCKQUOTE THEAD TBODY TFOOT TR CODE DIV".split(" "),
);
const DIV_TAGS = new Set(["SECTION", "DETAILS", "SUMMARY"]);

const inside = (node: Node) => [...node.childNodes].map(convert).join("");

/** A web picture becomes a link: pasting it would load it, which in the chat takes a click. */
function picture(image: Element): string {
  const source = image.getAttribute("src") ?? "";
  const name = escapeHtml(image.getAttribute("alt") || image.getAttribute("title") || "");
  if (/^data:image\//i.test(source)) return `<img src="${escapeHtml(source)}" alt="${name}">`;
  if (!/^https?:/i.test(source) || image.closest("a")) return name;
  return `<a href="${escapeHtml(source)}">${name || escapeHtml(source)}</a>`;
}

function cell(element: Element): string {
  const tag = element.tagName.toLowerCase();
  const align = (element as HTMLElement).style.textAlign || element.getAttribute("align") || "";
  const spans = ["colspan", "rowspan"].map((name) => {
    const count = Number(element.getAttribute(name));
    return count > 1 ? ` ${name}="${count}"` : "";
  });
  const style = /^(left|center|right)$/.test(align) ? ` style="text-align:${align}"` : "";
  return `<${tag}${spans.join("")}${style}>${inside(element)}</${tag}>`;
}

function convert(node: Node): string {
  if (node.nodeType === Node.TEXT_NODE) return escapeHtml(node.textContent ?? "");
  if (!(node instanceof Element)) return "";
  // A picture in the chat is a button that enlarges it.
  if (node.classList.contains("img-inline")) return [...node.querySelectorAll("img")].map(picture).join("");
  if (node.matches("input[type=checkbox]")) return (node as HTMLInputElement).checked ? "☑" : "☐";
  if (isSkipped(node) || node.hasAttribute("data-footnote-backref")) return "";

  if (node.classList.contains("katex-display")) return `<div style="text-align:center">${formulaHtml(node)}</div>`;
  if (node.classList.contains("katex")) return formulaHtml(node);

  const isCode = node.tagName === "PRE" && !node.querySelector("[data-code], [data-mermaid]");
  if (isCode || node.hasAttribute("data-code")) {
    return codeHtml(plainText(node).replace(/\n$/, ""));
  }

  const tag = node.tagName;
  if (KEPT_TAGS.has(tag) || DIV_TAGS.has(tag)) {
    const name = DIV_TAGS.has(tag) ? "div" : tag.toLowerCase();
    const inner = inside(node);
    return inner.trim() || tag === "TR" ? `<${name}>${inner}</${name}>` : inner;
  }

  switch (tag) {
    // A callout's title takes the first line away and leaves its break behind.
    case "BR":
      return node.previousSibling ? "<br>" : "";
    case "HR":
      return "<hr>";
    case "OL": {
      const start = Number(node.getAttribute("start") ?? 1);
      return `<ol${start === 1 ? "" : ` start="${start}"`}>${inside(node)}</ol>`;
    }
    // Without lines of its own, a table pasted into an e-mail shows none.
    case "TABLE":
      return `<table border="1" cellpadding="6" style="border-collapse:collapse">${inside(node)}</table>`;
    case "TH":
    case "TD":
      return cell(node);
    case "IMG":
      return picture(node);
    case "A": {
      const href = node.getAttribute("href") ?? "";
      return /^(https?|mailto):/i.test(href) ? `<a href="${escapeHtml(href)}">${inside(node)}</a>` : inside(node);
    }
    default:
      return inside(node);
  }
}

/** HTML for a rendered piece of reply. */
export function toPasteHtml(root: Node): string {
  return inside(root).trim();
}

/**
 * Shows the HTML a model wrote for a document, without letting it be a web page.
 *
 * The converters that turn this markup into .docx and .xlsx read inline styles
 * and nothing else, so a <style> block is dropped here too: the preview is then
 * what the document will look like rather than what a browser would draw.
 */

import { loadsFiles, withoutLoading } from "./safeCss";
import { attributesOf, bodyOf, childrenOf, drop, dropAttribute, headOf, lastChildOf, tagOf, unwrap } from "./domMembers";

const ALLOWED_TAGS = new Set([
  "a", "article", "aside", "b", "blockquote", "br", "button", "caption", "circle", "code",
  "col", "colgroup", "dd", "details", "div", "dl", "dt", "em", "figcaption", "figure",
  "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hr", "i", "img",
  "input", "label", "li", "line", "main", "mark", "nav", "ol", "option", "p", "path",
  "polygon", "polyline", "pre", "rect", "s", "section", "select", "small", "span",
  "strong", "sub", "summary", "sup", "svg", "table", "tbody", "td", "textarea",
  "tfoot", "th", "thead", "tr", "u", "ul",
]);

/** Everything not here is dropped, which is what keeps an event handler out. */
const ALLOWED_ATTRIBUTES = new Set([
  "align", "alt", "bgcolor", "checked", "class", "color", "cols", "colspan",
  "cx", "cy", "d", "disabled", "fill", "for", "height", "href", "id", "name",
  "placeholder", "points", "r", "rows", "rowspan", "rx", "ry", "selected", "src",
  "stroke", "stroke-linecap", "stroke-linejoin", "stroke-width", "style", "title",
  "type", "value", "viewbox", "width", "x", "x1", "x2", "xmlns", "y", "y1", "y2",
]);

const SAFE_URL = /^(https?:|mailto:|data:image\/(png|jpe?g|gif|webp|bmp);base64,)/i;
/** A src loads by itself, so only inline pictures: a web address could carry the page's text out. */
const SAFE_SRC = /^data:image\/(png|jpe?g|gif|webp|bmp);base64,/i;

/** A style that scripts rather than styles. */
const UNSAFE_STYLE = /expression\s*\(|(?:javascript|data|vbscript):/i;
/** Attributes whose value is CSS. */
const CSS_ATTRIBUTES = new Set(["fill", "stroke", "style"]);
/** What the media list of a style may hold. It names a kind of screen, never a file. */
const PLAIN_MEDIA = /^[\w\s(),:.<>=/-]*$/;

/** How each style starts that has been through scopeCss. */
const SCOPE = "@scope (.chrome-html-canvas)";

function scopeCss(css: string): string {
  // A word takes the place of what is taken out: with nothing there, the text around it could join into a new name.
  const plainCss = css.replace(/expression\s*\(/gi, "blocked(").replace(/(?:javascript|data|vbscript):/gi, "blocked:");
  const cleanCss = withoutLoading(plainCss)
    .replace(/(^|[\s,}])(body|html)\b/gi, "$1:scope")
    // Last, whatever came before: no tag may start in here, or the style element could end early.
    .replace(/<(?=[a-z/!?])/gi, "< ");
  return `${SCOPE} {\n${cleanCss}\n}`;
}

export function isHtmlContent(content: string): boolean {
  const trimmed = content.trim();
  return (
    /^\s*<!doctype\s+html/i.test(trimmed) ||
    /<\s*(?:html|head|style|body|div|p|h[1-6]|table|section|article|ul|ol|span|strong|em)\b/i.test(trimmed)
  );
}

/** Takes out of a page all that could act rather than show. */
function clean(node: Element, allowStyles: boolean) {
  for (const child of childrenOf(node)) {
    const tag = tagOf(child);

    if (tag === "style" && allowStyles) {
      for (const attribute of attributesOf(child)) {
        const media = attribute.name === "media" && PLAIN_MEDIA.test(attribute.value) && !loadsFiles(attribute.value);
        if (!media) dropAttribute(child, attribute.name);
      }
      continue;
    }

    if (!ALLOWED_TAGS.has(tag)) {
      // A <div> wrapper is worth keeping the contents of; a <script> is not.
      if (tag === "script" || tag === "style" || tag === "iframe" || tag === "object" || tag === "embed") {
        drop(child);
      } else {
        clean(child, allowStyles);
        unwrap(child);
      }
      continue;
    }

    for (const attribute of attributesOf(child)) {
      const name = attribute.name.toLowerCase();

      if (!ALLOWED_ATTRIBUTES.has(name)) {
        dropAttribute(child, attribute.name);
        continue;
      }
      const value = attribute.value.trim();
      if ((name === "href" && !SAFE_URL.test(value)) || (name === "src" && !SAFE_SRC.test(value))) {
        dropAttribute(child, attribute.name);
        continue;
      }
      if (CSS_ATTRIBUTES.has(name) && (UNSAFE_STYLE.test(attribute.value) || loadsFiles(attribute.value))) {
        dropAttribute(child, attribute.name);
      }
    }

    clean(child, allowStyles);
  }
}

/** A style inside a drawing or formula is read as markup again when the page is written out, so none stays. */
const DRAWN_STYLES = "svg style, math style";
const MAX_READS = 4;

/** The page as text. Reading drops one line break at the start of these, so one more is written. */
function write(body: Element): string {
  for (const element of body.querySelectorAll("pre, textarea")) {
    if (element.firstChild instanceof Text && element.firstChild.data.startsWith("\n")) element.prepend("\n");
  }
  return body.innerHTML;
}

/** The page as text that reads back as exactly itself, or null. A browser can read written markup differently
 * from the tree it came from, so what is checked here is what will be shown. */
function settle(body: Element, allowStyles: boolean): string | null {
  let page = write(body);
  for (let read = 0; read < MAX_READS; read++) {
    const again = bodyOf(new DOMParser().parseFromString(`<!doctype html><body>${page}`, "text/html"));
    for (const style of again.querySelectorAll("style")) {
      const css = style.textContent ?? "";
      if (style.matches(DRAWN_STYLES) || !css.startsWith(SCOPE) || loadsFiles(css)) style.remove();
    }
    clean(again, allowStyles);
    const next = write(again);
    if (next === page) return page;
    page = next;
  }
  return null;
}

/** The markup with everything that could act rather than show stripped out of it. */
export function sanitizeHtml(html: string, injectCaret = false, allowStyles = false): string {
  if (typeof window === "undefined" || !window.DOMParser) return "";

  // Auto-close unclosed <style> or <script> during streaming so subsequent elements aren't swallowed
  let preprocessed = html;
  if (/<style\b/i.test(preprocessed) && !/<\/style>/i.test(preprocessed)) {
    const match = preprocessed.match(/<\/?(?:body|head|div|p|h[1-6]|table|section|ul|ol)\b/i);
    if (match && match.index !== undefined) {
      preprocessed = preprocessed.slice(0, match.index) + "</style>" + preprocessed.slice(match.index);
    } else {
      preprocessed += "</style>";
    }
  }
  if (/<script\b/i.test(preprocessed) && !/<\/script>/i.test(preprocessed)) {
    const match = preprocessed.match(/<\/?(?:body|head|div|p|h[1-6]|table|section|ul|ol)\b/i);
    if (match && match.index !== undefined) {
      preprocessed = preprocessed.slice(0, match.index) + "</script>" + preprocessed.slice(match.index);
    } else {
      preprocessed += "</script>";
    }
  }

  const parsed = new DOMParser().parseFromString(preprocessed, "text/html");
  const body = bodyOf(parsed);
  if (!body) return "";

  if (allowStyles) {
    const headStyles = Array.from(headOf(parsed).querySelectorAll("style"));
    for (const styleEl of headStyles) {
      body.insertBefore(styleEl, body.firstChild);
    }
  }

  if (allowStyles) {
    for (const styleEl of body.querySelectorAll(DRAWN_STYLES)) styleEl.remove();
    for (const styleEl of Array.from(body.querySelectorAll("style"))) {
      const raw = styleEl.textContent || "";
      styleEl.textContent = scopeCss(raw);
    }
  }

  clean(body, allowStyles);

  const page = settle(body, allowStyles);
  // No ordinary page needs that many reads. One that does is shown without styles, or not at all.
  if (page === null) return allowStyles ? sanitizeHtml(html, injectCaret) : "";
  body.innerHTML = page;

  if (injectCaret) {
    // Called this way because a page can have a picture or a form named createElement.
    const make = (tag: string) => Document.prototype.createElement.call(parsed, tag) as HTMLElement;
    const caret = make("span");
    caret.className = "ember-caret";
    caret.setAttribute("aria-hidden", "true");
    let last = lastChildOf(body);
    if (!last) {
      const p = make("p");
      p.appendChild(caret);
      body.appendChild(p);
    } else {
      let target: Element = body;
      for (; last; last = lastChildOf(last)) target = last;
      Element.prototype.append.call(target, caret);
    }
  }

  return write(body);
}

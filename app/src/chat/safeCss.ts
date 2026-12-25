import type { Element, Root } from "hast";
import { visit } from "unist-util-visit";

/** What a reply may style. Nothing here can load a file or lift an element out of its place in the text. */
const STYLE_PROPERTIES = new Set([
  "align-items", "background", "background-color", "border", "border-collapse", "border-color", "border-radius",
  "border-spacing", "border-style", "border-width", "color", "direction", "display", "flex", "flex-basis",
  "flex-direction", "flex-grow", "flex-shrink", "flex-wrap", "font", "font-family", "font-size", "font-style",
  "font-variant", "font-weight", "gap", "grid-template-columns", "height", "justify-content", "letter-spacing",
  "line-height", "list-style", "list-style-type", "max-height", "max-width", "min-height", "min-width", "opacity",
  "overflow-wrap", "text-align", "text-decoration", "text-decoration-color", "text-decoration-line",
  "text-decoration-style", "text-indent", "text-transform", "vertical-align", "white-space", "width",
  "word-break", "word-spacing",
]);
const STYLE_SIDES = /^(?:border|margin|padding)(?:-(?:top|right|bottom|left|block|inline|start|end))*(?:-(?:color|style|width|radius))?$/;

/** Plain words, numbers and colours. Without quotes, backslashes and other functions, no address can be written. */
const STYLE_VALUE = /^(?:[\w\s.,%#+-]|\b(?:rgba?|hsla?)\([\d\s.,%/+-]+\))+$/i;
/** A negative length would pull text over what is next to it. */
const NEGATIVE = /(?<!\w)-[\d.]/;

/** The declarations of an inline style that only change how text looks. */
export function safeStyle(style: string): string {
  return style
    .split(";")
    .map((declaration) => {
      const colon = declaration.indexOf(":");
      const property = declaration.slice(0, Math.max(colon, 0)).trim().toLowerCase();
      const value = declaration.slice(colon + 1).trim();
      const known = STYLE_PROPERTIES.has(property) || STYLE_SIDES.test(property);
      return known && STYLE_VALUE.test(value) && !NEGATIVE.test(value) ? `${property}: ${value}` : "";
    })
    .filter(Boolean)
    .join("; ");
}

export function rehypeSafeStyle() {
  return (tree: Root) => {
    visit(tree, "element", (element: Element) => {
      if (element.properties.style === undefined) return;
      const style = safeStyle(String(element.properties.style));
      if (style) element.properties.style = style;
      else delete element.properties.style;
    });
  };
}

/** Every way CSS names a file. `image(` counts only with a quote in it, as `image(name)` is ordinary text in a diagram. */
const LOADING_CSS = /(?:@import\b|(?<![\w-])(?:url|src|(?:-webkit-)?(?:image-set|cross-fade)|image(?=\s*\([^)]*["']))\s*\()/gi;

/** Text with its CSS, JSON or YAML escapes written out, so a spelled-out name reads the same as a plain one. */
export const withoutEscapes = (text: string): string =>
  text
    .replace(/\\(?:x([0-9a-fA-F]{2})|u([0-9a-fA-F]{4})|U([0-9a-fA-F]{8})|([0-9a-fA-F]{1,6})(?:\r\n|\s)?)/g, (_, ...groups: (string | undefined)[]) => {
      const point = Number.parseInt(groups.slice(0, 4).find(Boolean) ?? "", 16);
      return point > 0 && point <= 0x10ffff ? String.fromCodePoint(point) : "";
    })
    .replace(/\\/g, "");

/** Whether any part of this CSS could fetch a file. */
export const loadsFiles = (css: string): boolean => withoutEscapes(css).search(LOADING_CSS) >= 0;

/** A style sheet in which every way to fetch a file is an unknown name, which the browser skips. */
export function withoutLoading(css: string): string {
  if (!loadsFiles(css)) return css;
  return withoutEscapes(css).replace(LOADING_CSS, (name) => (name.startsWith("@") ? "@blocked" : "blocked("));
}

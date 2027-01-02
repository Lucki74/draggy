/** Makes a page fit its frame. Runs inside a page with scripts, and from the app for one without. */

/** A length that goes by the height of the window. */
const WINDOW_LENGTH = /(^|[^\w.-])(-?[\d.]+)[dls]?v(h|b|min|max)\b/gi;
const TALL = /^(?:min-)?(?:height|block-size)$/;

const held = new WeakMap<Document, number>();

/** The height of the window that was held for a page. */
export const heldWindow = (page: Document): number | undefined => held.get(page);

/** A frame gets as tall as its page, so a page as tall as its window and a bit more never fits. From here on its styles
 * see a window of this height, whatever the frame does. */
export function holdWindow(page: Document, height: number): void {
  held.set(page, height);
  const root = page.documentElement;
  let fillsWindow = false;
  const hold = (style: CSSStyleDeclaration, isOfRoot: () => boolean) => {
    // A part that is fixed to the window makes no page taller.
    if (style.position === "fixed") return;
    for (const name of [...style]) {
      const value = style.getPropertyValue(name);
      const next = value.replace(WINDOW_LENGTH, (_, before: string, count: string, unit: string) =>
        /^[hb]$/i.test(unit) ? `${before}${(Number(count) * height) / 100}px` : `${before}calc(${count} * ${unit}(1vw, ${height / 100}px))`,
      );
      if (next !== value) style.setProperty(name, next, style.getPropertyPriority(name));
      if (TALL.test(name) && value.includes("%") && isOfRoot()) fillsWindow = true;
    }
  };
  const holdAll = (rules: CSSRuleList) => {
    for (const rule of rules as Iterable<CSSRule & Partial<CSSStyleRule & CSSKeyframeRule>>) {
      const { selectorText, keyText, style, cssRules } = rule;
      if (style && (selectorText || keyText)) hold(style, () => Boolean(selectorText && root.matches(selectorText)));
      if (cssRules) holdAll(cssRules);
    }
  };
  for (const sheet of [...page.styleSheets, ...(page.adoptedStyleSheets ?? [])]) holdAll(sheet.cssRules);
  for (const element of page.querySelectorAll<HTMLElement>("[style]")) if (element !== root) hold(element.style, () => false);
  if (!root.style.getPropertyPriority("height")) hold(root.style, () => true);
  if (!fillsWindow) return;
  // Shares of the window's height count from the content of <html>. The rest of the frame is room below, for its ground.
  const own = { height: `${height}px`, "min-height": "0", "box-sizing": "content-box", "padding-bottom": `calc(100vh - ${height}px)` };
  for (const [name, value] of Object.entries(own)) root.style.setProperty(name, value, "important");
}

/** How wide the page was when a table was made to scroll. */
const scrolled = new WeakMap<HTMLElement, number>();
const SCROLLS = { display: "block", "overflow-x": "auto", "overflow-y": "hidden", "min-width": "0", "max-width": "100%" };

/** Whether a part of the table is out of reach. One in a box that scrolls is not. */
function isCut(table: HTMLElement, view: Window): boolean {
  const root = table.ownerDocument.documentElement;
  const { left, right } = table.getBoundingClientRect();
  for (let box = table.parentElement; box && box !== root; box = box.parentElement) {
    const { overflowX } = view.getComputedStyle(box);
    if (/auto|scroll/.test(overflowX) && box !== table.ownerDocument.body) return false;
    const edge = box.getBoundingClientRect();
    if (/hidden|clip/.test(overflowX) && (right > edge.right + 1 || left < edge.left - 1)) return true;
  }
  return right > root.clientWidth + 1 || left < -1;
}

/** A table wider than the page scrolls by itself, and the rest of the page stays where it is. */
export function fitTables(page: Document): void {
  const view = page.defaultView;
  if (!view) return;
  const width = page.documentElement.clientWidth;
  for (const table of page.querySelectorAll("table")) {
    const before = scrolled.get(table);
    // Its place is kept while it still needs it.
    if (before === width && table.scrollWidth > table.clientWidth) continue;
    if (before !== undefined) {
      for (const name of Object.keys(SCROLLS)) table.style.removeProperty(name);
      scrolled.delete(table);
    }
    if (table.parentElement?.closest("table") || !isCut(table, view)) continue;
    for (const [name, value] of Object.entries(SCROLLS)) table.style.setProperty(name, value, "important");
    scrolled.set(table, width);
    // A box in a row or a grid is at least as wide as what is in it, unless it is told otherwise.
    for (let box = table.parentElement; box && box !== page.body && isCut(table, view); box = box.parentElement) {
      box.style.setProperty("min-width", "0", "important");
      box.style.setProperty("max-width", "100%", "important");
    }
  }
}

// One script brings both into a page.
export { paintPage } from "./colours";

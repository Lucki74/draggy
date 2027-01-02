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

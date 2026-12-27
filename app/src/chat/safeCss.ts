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

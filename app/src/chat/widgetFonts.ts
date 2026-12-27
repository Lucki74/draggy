import latin from "@fontsource-variable/geologica/files/geologica-latin-wght-normal.woff2?inline";
import cyrillic from "@fontsource-variable/geologica/files/geologica-cyrillic-wght-normal.woff2?inline";

/** The font of the look in widgetLook.ts. A drawn page loads no files, so it brings its font as text. That is 55 KB,
 * so load this with import() when there is a page to draw. */
export const WIDGET_FONTS = `@font-face{font-family:Draggy;font-weight:100 900;src:url(${latin}) format("woff2")}
@font-face{font-family:Draggy;font-weight:100 900;src:url(${cyrillic}) format("woff2");unicode-range:U+301,U+400-45F,U+490-491,U+4B0-4B1,U+2116}`;

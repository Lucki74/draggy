import { attributesOf, bodyOf, dropAttribute, nodesOf, rootOf, tagOf } from "./domMembers";
import { sanitizeHtml } from "./htmlPreview";
import { hasOwnLook } from "./rawHtml";

/** Turns HTML from a reply into a page for a frame that runs no scripts and loads nothing. */

/** Longer code is shown as code only. */
const MAX_CHARS = 200_000;
const LOOK_ID = "draggy-look";

/** The frame's own wall behind the cleaned markup: styles written in the page, pictures written in the page, nothing else. */
const POLICY = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; form-action 'none'; base-uri 'none'";

export interface HtmlDrawing {
  /** The whole document of the frame, but for its first colours. */
  page: string;
  /** The code has scripts, and the drawing goes without them. */
  hasScripts: boolean;
  /** Something is there to see, with a look of its own. If not, the code says more than the drawing. */
  isFinished: boolean;
}

const runsScripts = (page: Document) =>
  [...rootOf(page).querySelectorAll("*")].some(
    (element) => tagOf(element) === "script" || attributesOf(element).some(({ name, value }) => /^on/i.test(name) || /^\s*javascript:/i.test(value)),
  );

/** A page and a form answer with their own part of such a name, where the app reads the DOM's member to measure and
 * colour the frame. */
const hidesMember = (name: string) => name in Document.prototype || name in HTMLFormElement.prototype;

/** Takes out links, which would load their address into the frame, and names the app would trip over. Any other name
 * stays, as styles and groups of radio buttons go by them. */
function dropLinksAndNames(body: Element) {
  for (const element of body.querySelectorAll("[href], [name], [id]")) {
    for (const { name, value } of attributesOf(element)) {
      if (name === "href" || ((name === "name" || name === "id") && hidesMember(value))) dropAttribute(element, name);
    }
  }
}

/** The class and style a page gives its <body>, cleaned like any other. */
function bodyAttributes(page: Document): string {
  const stand = document.createElement("div");
  for (const name of ["class", "style", "dir", "lang"]) {
    const value = bodyOf(page).getAttribute(name) ?? rootOf(page).getAttribute(name);
    if (value) stand.setAttribute(name, value);
  }
  // Cut off by length: some engines leave a > in a value as it is, so it does not mark the end of the tag.
  const [open, close] = ["<div", "></div>"];
  const clean = sanitizeHtml(stand.outerHTML, false, true);
  return clean.startsWith(open) && clean.endsWith(close) ? clean.slice(open.length, -close.length) : "";
}

export function drawHtml(source: string): HtmlDrawing | null {
  if (source.length > MAX_CHARS) return null;
  const written = new DOMParser().parseFromString(source, "text/html");
  // With its body opened first, or a style at the start would end up in the head.
  const body = bodyOf(new DOMParser().parseFromString(`<!doctype html><body>${sanitizeHtml(source, false, true)}`, "text/html"));
  dropLinksAndNames(body);
  const hasText = [...body.querySelectorAll("*"), body].some(
    (element) => tagOf(element) !== "style" && nodesOf(element).some((node) => node.nodeType === Node.TEXT_NODE && node.nodeValue?.trim()),
  );
  const isVisible = hasText || body.querySelector("svg, img, hr, input, button, textarea, select, [style]") !== null;

  return {
    page: `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${POLICY}"><style id="${LOOK_ID}"></style></head><body${bodyAttributes(written)}>${body.innerHTML}</body></html>`,
    hasScripts: runsScripts(written),
    isFinished: isVisible && hasOwnLook(source),
  };
}

interface Look {
  dark: boolean;
  background: string;
  text: string;
  /** What 1rem is, as in the app, so the page follows the text size of the settings. */
  rem: string;
}

type Colours = Omit<Look, "rem">;
const PAPER: Colours = { dark: false, background: "#ffffff", text: "#1a1e24" };
const NIGHT: Colours = { dark: true, background: "#15171a", text: "#e7eaed" };

/** With a background of its own on <html>, a page's <body> would colour only as far as its text goes. */
const lookCss = ({ dark, background, text, rem }: Look, hasOwnPaper = false) => `html{color-scheme:${dark ? "dark" : "light"};${hasOwnPaper ? "" : `background:${background};`}color:${text};font:${rem}/1.5 system-ui,sans-serif}
body{margin:0;font-size:0.875rem;padding:16px;box-sizing:border-box;overflow-wrap:break-word}
img,svg{max-width:100%}
a{text-decoration:underline}
::-webkit-scrollbar{width:8px;height:8px}
::-webkit-scrollbar-track{background:${background}}
::-webkit-scrollbar-thumb{background:color-mix(in srgb,${text} 30%,${background});border-radius:8px}`;

/** The look of the app, and the opposite ones for a page that cannot be read in them. */
function looks(): Look[] {
  const dark = document.body.classList.contains("dark");
  const style = getComputedStyle(document.body);
  const background = style.getPropertyValue("--surface-base").trim();
  const text = style.getPropertyValue("--text-primary").trim();
  const [app, other] = dark ? [NIGHT, PAPER] : [PAPER, NIGHT];
  const rem = getComputedStyle(document.documentElement).fontSize || "1rem";
  return [{ ...(background && text ? { dark, background, text } : app), rem }, { ...other, rem }];
}

const EMPTY_LOOK = `<style id="${LOOK_ID}"></style>`;

/** The page with the app's colours in it from the start. */
export const withFirstLook = (page: string): string => page.replace(EMPTY_LOOK, () => EMPTY_LOOK.replace("><", () => `>${lookCss(looks()[0])}<`));

const channels = (color: string) => (/^rgba?\(/.test(color) ? (color.match(/[\d.]+/g) ?? []).map(Number) : null);

function luminance([red, green, blue]: number[]): number {
  const part = (value: number) => (value / 255 <= 0.04 ? value / 255 / 12.92 : ((value / 255 + 0.055) / 1.055) ** 2.4);
  return 0.2126 * part(red) + 0.7152 * part(green) + 0.0722 * part(blue);
}

function contrast(one: number[], other: number[]): number {
  const [low, high] = [luminance(one), luminance(other)].sort((a, b) => a - b);
  return (high + 0.05) / (low + 0.05);
}

/** The solid colour behind an element, or null when a picture or a gradient is there. */
function behind(element: Element, view: Window): number[] | null {
  for (let at: Element | null = element; at; at = at.parentElement) {
    const style = view.getComputedStyle(at);
    if (style.backgroundImage !== "none") return null;
    const color = channels(style.backgroundColor);
    if (color && (color[3] ?? 1) > 0.5) return color;
  }
  return null;
}

const SHAPES = "svg text, svg path, svg line, svg polyline, svg polygon, svg rect, svg circle, svg ellipse";
/** Enough of a page to know. */
const LOOKED_AT = 400;
/** Below this, text is as good as invisible. */
const MIN_CONTRAST = 1.7;

/** Whether some text, or a drawing on a dark page, has nearly the colour of what is behind it. */
function isUnreadable(page: Document, view: Window, dark: boolean): boolean {
  const hides = (element: Element, color: string) => {
    const paint = channels(color);
    const back = paint && (paint[3] ?? 1) > 0.5 ? behind(element, view) : null;
    return paint !== null && back !== null && contrast(paint, back) < MIN_CONTRAST;
  };
  const texts = page.createTreeWalker(page.body, NodeFilter.SHOW_TEXT);
  for (let seen = 0; seen < LOOKED_AT && texts.nextNode(); seen++) {
    const element = texts.currentNode.parentElement;
    if (!element || !texts.currentNode.nodeValue?.trim() || element.closest("style, svg") || element.getClientRects().length === 0) continue;
    if (hides(element, view.getComputedStyle(element).color)) return true;
  }
  if (!dark) return false;
  return [...page.querySelectorAll(SHAPES)].slice(0, LOOKED_AT).some((shape) => {
    const { fill, stroke } = view.getComputedStyle(shape);
    // A line has the default fill too, which nobody sees.
    return hides(shape.closest("svg")!, fill === "none" || shape.localName === "line" ? stroke : fill);
  });
}

/** Gives the page its first colours. Most pages are written for black text on white, so one that cannot be read in the
 * app's colours gets the other ones. */
export function paintDrawing(page: Document): void {
  const sheet = page.getElementById(LOOK_ID);
  const view = page.defaultView;
  if (!sheet || !view) return;
  const { backgroundColor, backgroundImage } = view.getComputedStyle(page.querySelector("body")!);
  const hasOwnPaper = backgroundImage !== "none" || (channels(backgroundColor)?.[3] ?? 1) > 0.5;
  const [app, other] = looks();
  for (const look of [app, other, app]) {
    sheet.textContent = lookCss(look, hasOwnPaper);
    if (!isUnreadable(page, view, look.dark)) return;
  }
}

/** What a page that fills whatever height it is given gets. */
const FILLING_PX = 320;
/** Room around a page that centres itself, above and below together. */
const CENTRED_ROOM_PX = 32;

/** Whether an element is laid out in the page's own flow. What is placed out of the top on purpose, like a round shape
 * in a corner or a link for keyboards, is not. */
function isInFlow(element: Element, view: Window): boolean {
  for (let at: Element | null = element; at; at = at.parentElement) if (/absolute|fixed/.test(view.getComputedStyle(at).position)) return false;
  return true;
}

/** How tall the page is by itself. Nobody can scroll to what sticks out above the top, so a page that does gets the
 * room it needs, or is moved down. */
export function drawingHeight(frame: HTMLIFrameElement): number {
  const root = frame.contentDocument?.documentElement;
  const view = frame.contentWindow;
  if (!root || !view) return 0;
  const shown = frame.style.height;
  const elements = [...root.querySelectorAll("body *")].slice(0, LOOKED_AT);
  const place = (height: number) => {
    frame.style.height = `${height}px`;
    return elements.map((element) => element.getBoundingClientRect()).map(({ top, bottom }) => ({ top: top + root.scrollTop, bottom: bottom + root.scrollTop }));
  };

  root.style.paddingTop = "";
  // In a frame with no height, so that a page sized by its frame does not grow for ever.
  const flat = place(0);
  let height = root.scrollHeight;
  // A body as tall as the window is shorter than what it holds here, and its room below is lost in that.
  const body = root.querySelector("body")!;
  const room = parseFloat(view.getComputedStyle(body).paddingBottom) || 0;
  const lowest = flat.reduce((low, { bottom }) => Math.max(low, bottom), 0);
  if (lowest > body.getBoundingClientRect().bottom + root.scrollTop) height = Math.min(height + room, Math.max(height, lowest + room));
  let above = 0;
  if (flat.some(({ top }) => top < 0)) {
    let needed = 0;
    place(FILLING_PX).forEach(({ top }, index) => {
      const from = flat[index];
      if (from.top >= 0) return;
      // How far it comes down for each pixel of height: half of one when it is centred, not at all when it is not.
      const share = (top - from.top) / FILLING_PX;
      if (share > 0.1) needed = Math.max(needed, -from.top / share, share < 0.9 ? from.bottom / (1 - share) : 0);
      else if (from.top < above && isInFlow(elements[index], view)) above = from.top;
    });
    if (needed > height) height = Math.ceil(needed) + CENTRED_ROOM_PX;
  }
  if (height < 40) {
    frame.style.height = `${FILLING_PX}px`;
    if (root.scrollHeight >= FILLING_PX && root.querySelector("body > *")) height = Math.max(height, body.scrollHeight);
  }
  if (above < 0) root.style.paddingTop = `${-above}px`;
  frame.style.height = shown;
  return height - above;
}

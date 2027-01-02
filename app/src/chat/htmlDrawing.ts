import { attributesOf, bodyOf, dropAttribute, nodesOf, rootOf, tagOf } from "./domMembers";
import { paintPage } from "./drawing/colours";
import { holdWindow } from "./drawing/fit";
import { FILLING_PX } from "./drawing/heights";
import { mendPage } from "./drawing/mending";
import { sanitizeHtml } from "./htmlPreview";
import { hasScene, sceneCss } from "./drawing/sceneFrame";
import { hasOwnLook } from "./rawHtml";
import { widgetLooks } from "./widgetLook";

/** Turns HTML from a reply into a page for a frame that runs no scripts and loads nothing. */

/** Longer code is shown as code only. */
export const MAX_CHARS = 200_000;
const LOOK_ID = "draggy-look";

/** The frame's own wall behind the cleaned markup: styles, pictures and the font written in the page, nothing else. */
const POLICY = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; form-action 'none'; base-uri 'none'";

export interface HtmlDrawing {
  /** The whole document of the frame, but for its first colours. */
  page: string;
  /** The code has scripts, and the drawing goes without them. */
  hasScripts: boolean;
  /** It has a 3D scene, which stands empty in the page. */
  hasScene: boolean;
  /** The code says how it looks. If not, it has the look of the app. */
  hasOwnLook: boolean;
  /** Something is there to see without scripts. If not, the code says more than the drawing. */
  showsWithoutScripts: boolean;
}

const runsScripts = (page: Document) =>
  [...rootOf(page).querySelectorAll("*")].some(
    (element) => tagOf(element) === "script" || attributesOf(element).some(({ name, value }) => /^on/i.test(name) || /^\s*javascript:/i.test(value)),
  );

/** A page and a form answer with their own part of such a name, where the app reads the DOM's member to measure and
 * colour the frame. */
const hidesMember = (name: string) => name in Document.prototype || name in HTMLFormElement.prototype;

/** Takes out links, which would load their address into the frame, and names the app would trip over. Any other name
 * stays, as styles and groups of radio buttons go by them. Nobody should type a password into a drawing, so none of its
 * fields looks as if it were safe there. */
export function dropTraps(body: Element) {
  for (const field of body.querySelectorAll("input[type=password]")) field.setAttribute("type", "text");
  for (const element of body.querySelectorAll("[href], [name], [id]")) {
    for (const { name, value } of attributesOf(element)) {
      if (name === "href" || ((name === "name" || name === "id") && hidesMember(value))) dropAttribute(element, name);
    }
  }
}

/** An element with the class and style a page gives its <body>, still to be cleaned like any other. */
export function bodyStand(page: Document): HTMLElement {
  const stand = page.createElement("div");
  for (const name of ["class", "style", "dir", "lang"]) {
    const value = bodyOf(page).getAttribute(name) ?? rootOf(page).getAttribute(name);
    if (value) stand.setAttribute(name, value);
  }
  return stand;
}

function bodyAttributes(page: Document): string {
  // Cut off by length: some engines leave a > in a value as it is, so it does not mark the end of the tag.
  const [open, close] = ["<div", "></div>"];
  const clean = sanitizeHtml(bodyStand(page).outerHTML, false, true);
  return clean.startsWith(open) && clean.endsWith(close) ? clean.slice(open.length, -close.length) : "";
}

const pageOf = (attributes: string, body: string, css = "") =>
  `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${POLICY}"><style id="${LOOK_ID}"></style>${css && `<style>${css}</style>`}</head><body${attributes}>${body}</body></html>`;

/** A page with the app's look and nothing in it yet. */
export const emptyPage = (): string => pageOf("", "");

export function drawHtml(source: string): HtmlDrawing | null {
  if (source.length > MAX_CHARS) return null;
  const isScene = hasScene(source);
  const mended = mendPage(source, false);
  const written = new DOMParser().parseFromString(mended, "text/html");
  // With its body opened first, or a style at the start would end up in the head.
  const body = bodyOf(new DOMParser().parseFromString(`<!doctype html><body>${sanitizeHtml(mended, false, true)}`, "text/html"));
  dropTraps(body);
  for (const scene of body.querySelectorAll("a-scene")) scene.replaceChildren();
  const hasText = [...body.querySelectorAll("*"), body].some(
    (element) => tagOf(element) !== "style" && nodesOf(element).some((node) => node.nodeType === Node.TEXT_NODE && node.nodeValue?.trim()),
  );
  const isVisible = hasText || body.querySelector("svg, a-scene, img, hr, input, button, textarea, select, progress, meter, [style]:not(canvas)") !== null;

  return {
    page: pageOf(bodyAttributes(written), body.innerHTML, isScene ? sceneCss() : ""),
    hasScripts: runsScripts(written),
    hasScene: isScene,
    hasOwnLook: hasOwnLook(source),
    showsWithoutScripts: isVisible,
  };
}

const EMPTY_LOOK = `<style id="${LOOK_ID}"></style>`;

/** The page with the app's colours in it from the start. */
export const withFirstLook = (page: string): string => page.replace(EMPTY_LOOK, () => EMPTY_LOOK.replace("><", () => `>${widgetLooks()[0].css}<`) + (fonts ? `<style id="${FONTS_ID}">${fonts}</style>` : ""));

const FONTS_ID = "draggy-fonts";
let fonts: string | undefined;

/** Puts the fonts of the look into a page that has none yet. False when it has them already. */
export async function setFonts(page: Document): Promise<boolean> {
  fonts ??= (await import("./widgetFonts")).WIDGET_FONTS;
  const look = page.getElementById(LOOK_ID);
  if (!look || page.getElementById(FONTS_ID)) return false;
  const sheet = page.createElement("style");
  sheet.id = FONTS_ID;
  sheet.textContent = fonts;
  look.before(sheet);
  return true;
}

/** Enough of a page to know. */
const LOOKED_AT = 400;

export function paintDrawing(page: Document): void {
  const sheet = page.getElementById(LOOK_ID);
  if (sheet && page.defaultView) paintPage(page, sheet, widgetLooks());
}

/** Room around a page that centres itself, above and below together. */
const CENTRED_ROOM_PX = 32;

/** Whether an element is laid out in the page's own flow. What is placed out of the top on purpose, like a round shape
 * in a corner or a link for keyboards, is not. */
function isInFlow(element: Element, view: Window): boolean {
  for (let at: Element | null = element; at; at = at.parentElement) if (/absolute|fixed/.test(view.getComputedStyle(at).position)) return false;
  return true;
}

/** What is scrolled around an element, and how far. */
function scrolledAround(element: Element): [Element, number][] {
  const scrolled: [Element, number][] = [];
  for (let at = element.parentElement; at; at = at.parentElement) if (at.scrollTop !== 0) scrolled.push([at, at.scrollTop]);
  return scrolled;
}

/** How tall the page is by itself, or 0 while its frame has no width, which can last on a busy computer. */
export function drawingHeight(frame: HTMLIFrameElement): number {
  const page = frame.contentDocument;
  const view = frame.contentWindow;
  if (!page || !view?.innerWidth) return 0;
  const root = page.documentElement;
  const { overflow } = root.style;
  // The chat is shorter while this measures, which would take it away from its end.
  const scrolled = scrolledAround(frame);
  // A scrollbar would take width while this measures, and a picture as wide as the page would come out too low.
  root.style.overflow = "hidden";
  try {
    const height = heightAlone(frame, root, view);
    const shown = frame.style.height;
    const isMadeForWindow = needsWindow(frame, height);
    frame.style.height = shown;
    if (!isMadeForWindow) return height;
    holdWindow(page, FILLING_PX);
    return heightAlone(frame, root, view);
  } finally {
    root.style.overflow = overflow;
    for (const [element, top] of scrolled) if (element.scrollTop !== top) element.scrollTop = top;
  }
}

/** A part this low in a frame without a height has nothing of its own in it. An empty place of a draft is as tall. */
const FLAT_PX = 50;

/** Whether a page has a part as tall as its window: something else comes on top of it, or it lies flat in a frame that is
 * only as tall as the rest. */
function needsWindow(frame: HTMLIFrameElement, height: number): boolean {
  const page = frame.contentDocument!;
  const heightsIn = (window: number) => {
    frame.style.height = `${window}px`;
    return parts.map((part) => part.getBoundingClientRect().height);
  };
  const parts = [...page.querySelectorAll("body *")].slice(0, LOOKED_AT);
  const flat = heightsIn(0);
  const full = heightsIn(FILLING_PX);
  frame.style.height = `${height}px`;
  if (page.documentElement.scrollHeight > height + 1) return true;
  return parts.some((part, index) => flat[index] < FLAT_PX && full[index] - flat[index] > FILLING_PX / 2 && isInFlow(part, frame.contentWindow!));
}

/** Nobody can scroll to what sticks out above the top, so a page that does gets the room it needs, or is moved down. */
function heightAlone(frame: HTMLIFrameElement, root: HTMLElement, view: Window): number {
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

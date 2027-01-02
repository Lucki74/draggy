/** The colours of a page drawn in the chat. Most pages are written for black text on white. In a dark chat a white card
 * gets dark text, fields and buttons, and the page beside it keeps the ground of the chat. Runs inside a page with
 * scripts, and from the app for one without. */

/** A look the page can have: its rules, and what a page with a background of its own gets on top. */
export interface PageLook {
  dark: boolean;
  css: string;
  card?: string;
}

/** What gets the other look: the parts with a ground of their own, or the one box that the page is. */
type Way = "parts" | "box";

const SIDE = "data-draggy-side";
const WORDS = "data-draggy-words";
const GROUND = "data-draggy-ground";

/** Red, green and blue up to 255, and how solid it is. A mixed colour is given in shares of 1. */
function channels(color: string): number[] | null {
  const [, name] = /^(rgba?\(|color\(srgb )/.exec(color) ?? [];
  if (!name) return null;
  const parts = (color.slice(name.length).match(/[\d.]+(?:e-?\d+)?/g) ?? []).map(Number);
  return name.startsWith("rgb") ? parts : parts.map((part, index) => (index < 3 ? part * 255 : part));
}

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
/** From here on it is easy to read. */
const EASY_CONTRAST = 2.2;
/** A colour on its way to another one would be read as the old one. */
const AT_ONCE = "*{transition:none!important}";
/** The page gives the look's colours other values. */
const OWN_COLOURS = /--(?:canvas|surface|raised|text|muted|line|accent|series-\d)\s*:/;
/** The colours in the style sheet of a look. */
const VARIABLES = /^:where\(:root\)\{([^}]*)\}/;
const firm = ({ css }: PageLook) => css.replace(VARIABLES, (_, all: string) => `html,body{${all.replace(/;|$/g, "!important;")}}`);
/** White and black text are read equally well on a colour of this brightness. */
const MIDDLE = 0.18;
/** Below this, text on a part is not meant to have the colour it got from the page around it. */
const MIN_PART_CONTRAST = 3;

/** Whether some text, or a drawing on a dark page, has nearly the colour of what is behind it. */
function isUnreadable(page: Document, view: Window, dark: boolean, least = MIN_CONTRAST): boolean {
  const hides = (element: Element, color: string) => {
    const paint = channels(color);
    const strength = paint?.[3] ?? 1;
    // A page may want faint text. The look's own colours must not make any.
    if (!paint || (strength <= 0.5 && least < EASY_CONTRAST)) return false;
    const back = behind(element, view);
    return back !== null && contrast(back.map((part, index) => part + (paint[index] - part) * strength), back) < least;
  };
  const texts = page.createTreeWalker(page.body, NodeFilter.SHOW_TEXT);
  for (let seen = 0; seen < LOOKED_AT && texts.nextNode(); seen++) {
    const element = texts.currentNode.parentElement;
    if (!element || !texts.currentNode.nodeValue?.trim() || element.closest("script, style, svg") || element.getClientRects().length === 0) continue;
    if (hides(element, view.getComputedStyle(element).color)) return true;
  }
  if (!dark) return false;
  return [...page.querySelectorAll(SHAPES)].slice(0, LOOKED_AT).some((shape) => {
    const { fill, stroke } = view.getComputedStyle(shape);
    // A line has the default fill too, which nobody sees.
    return hides(shape.closest("svg")!, fill === "none" || shape.localName === "line" ? stroke : fill);
  });
}

/** Whether a part with this style is dark, or null when it has no solid ground of its own. */
function readPart({ backgroundColor, backgroundImage, color }: CSSStyleDeclaration): { isDark: boolean; isRead: boolean } | null {
  const ground = backgroundImage === "none" ? channels(backgroundColor) : null;
  if (!ground || (ground[3] ?? 1) <= 0.5) return null;
  const text = channels(color) ?? [0, 0, 0];
  const isRead = contrast(ground, text) >= MIN_PART_CONTRAST;
  return { isDark: luminance(ground) < (isRead ? luminance(text) : MIDDLE), isRead };
}

/** What each part needs from a look, as rules any rule of the page wins over. `own` is the page's own style: a colour it
 * names itself is not ours to change. */
function partCss(looks: PageLook[], own: string): string {
  const sides = looks.map(({ dark, css }) => {
    const all = VARIABLES.exec(css)?.[1] ?? "";
    const ours = all.split(";").filter((rule) => !rule.startsWith("--") || !own.includes(rule.slice(0, rule.indexOf(":") + 1)));
    return `:where([${SIDE}=${dark ? "dark" : "light"}]){${ours.join(";")}}`;
  });
  return `${sides.join("\n")}
:where([${WORDS}]){color:var(--text)}
:where([${GROUND}]){background:var(--canvas);padding:1rem;border-radius:var(--radius-large)}
:where(svg[${GROUND}]){padding:0;margin:1rem;max-width:calc(100% - 2rem);box-shadow:0 0 0 1rem var(--canvas)}`;
}

/** Takes all marks away again. */
function clearParts(page: Document): void {
  for (const part of page.querySelectorAll(`[${SIDE}],[${WORDS}],[${GROUND}]`)) for (const name of [SIDE, WORDS, GROUND]) part.removeAttribute(name);
}

/** The one box a page is, if it has no ground: the page beside it can stay as it is. */
function onlyBox(page: Document, view: Window): Element | null {
  const seen = [...page.querySelector("body")!.childNodes].filter((node) =>
    node instanceof (view as Window & typeof globalThis).Element ? !/^(script|style|link|meta|title|template)$/.test(node.localName) : node.nodeType === 3 && node.nodeValue!.trim(),
  );
  const [box] = seen as Element[];
  if (seen.length !== 1 || box.nodeType !== 1) return null;
  const { display, position, backgroundColor, backgroundImage } = view.getComputedStyle(box);
  if (backgroundImage !== "none" || (channels(backgroundColor)?.[3] ?? 1) > 0 || /absolute|fixed/.test(position)) return null;
  return box.localName === "svg" || /^(block|flex|grid|flow-root)$/.test(display) ? box : null;
}

/** Marks the parts whose ground is not that of the page around them. With `boxed`, a page that is one box without a
 * ground gets the other look for that box. Says whether anything is marked. */
function markParts(page: Document, isDark: boolean, boxed = false): boolean {
  clearParts(page);
  const view = page.defaultView!;
  const box = boxed ? onlyBox(page, view) : null;
  if (boxed && !box) return false;
  const sides = new Map<Element | null, boolean>();
  let isMarked = false;
  for (const part of [...page.querySelectorAll("body *")].slice(0, LOOKED_AT)) {
    const around = sides.get(part.parentElement) ?? isDark;
    const isInPicture = part.parentElement?.closest("svg");
    const own = part === box ? { isDark: !isDark, isRead: false } : isInPicture ? null : readPart(view.getComputedStyle(part));
    sides.set(part, own?.isDark ?? around);
    if (!own || own.isDark === around) continue;
    part.setAttribute(SIDE, own.isDark ? "dark" : "light");
    if (!own.isRead) part.setAttribute(WORDS, "");
    if (part === box) part.setAttribute(GROUND, "");
    isMarked = true;
  }
  return isMarked;
}

/** Gives the page its first colours. One with a light or dark background of its own gets fields and buttons that go with
 * it. One that cannot be read in its colours gets the other ones, no further than it takes. */
export function paintPage(page: Document, sheet: HTMLElement, given: PageLook[]): void {
  const view = page.defaultView!;
  const looks = [...given];
  sheet.textContent = looks[0].css + AT_ONCE;
  const { backgroundColor, backgroundImage } = view.getComputedStyle(page.querySelector("body")!);
  const paper = channels(backgroundColor) ?? [0, 0, 0, 0];
  const isCard = backgroundImage !== "none" || (paper[3] ?? 1) > 0;
  if (looks.length > 1 && backgroundImage === "none" && (paper[3] ?? 1) > 0.5 && luminance(paper) < MIDDLE !== looks[0].dark) looks.reverse();
  const own = [...page.querySelectorAll("style")].filter((style) => style !== sheet).map((style) => style.textContent).join("\n");
  let shown = "";
  const isReadableIn = (look: PageLook, way?: Way, css = look.css, least = MIN_CONTRAST) => {
    clearParts(page);
    const plain = css + ((isCard && look.card) || "");
    shown = way ? `${plain}\n${partCss(looks, own)}` : plain;
    sheet.textContent = shown + AT_ONCE;
    if (way && !markParts(page, look.dark, way === "box")) {
      if (way === "box") return false;
      shown = plain;
    }
    return !isUnreadable(page, view, look.dark, least);
  };
  const [first, other] = looks;
  const ways: [PageLook, Way?][] = [[first]];
  // Only the chat's look has colours that a part can take from the other one.
  if (other && VARIABLES.test(first.css)) ways.unshift([first, "parts"]);
  if (ways.length > 1 && !isCard) ways.push([first, "box"]);
  if (other) ways.push([other], [first]);
  const chosen = ways.find(([look, way]) => isReadableIn(look, way)) ?? [first];
  // A page may mix up text and background when it sets the look's colours itself. It gets ours after all, but only if that
  // makes all of it easy to read.
  if (OWN_COLOURS.test(own) && isUnreadable(page, view, chosen[0].dark, EASY_CONTRAST) && !looks.some((look) => isReadableIn(look, undefined, firm(look), EASY_CONTRAST))) isReadableIn(...chosen);
  sheet.textContent = shown;
}

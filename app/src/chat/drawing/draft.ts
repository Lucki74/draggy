import { bodyOf, headOf, nodesOf, rootOf } from "../domMembers";
import { bodyStand, drawingHeight, dropTraps, paintDrawing } from "../htmlDrawing";
import { PLAIN_MEDIA, clean, pageCss } from "../htmlPreview";
import { fitTables, heldWindow } from "./fit";
import { labelOf } from "./labels";
import { createMoves } from "./moves";
import { isEmpty, placeOf } from "./places";
import type { SceneState } from "./scene";
import { sceneCss } from "./sceneFrame";
import { createSceneLayer, type SceneLayer } from "./sceneLayer";
import { mayGoOn, readPage, type UnfinishedPage } from "./unfinished";
import { unstackScenes } from "./unstackScenes";

/** The picture of a page while it is written. It stands in a frame that runs nothing, and the app puts each part in
 * when it is whole. What is there stays where it is and is never made again. */

/** Parts that come whole, whatever is in them. */
const WHOLE = "p, h1, h2, h3, h4, h5, h6, label, button, select, a, summary, legend, pre, canvas, td, th, li, dt, dd, small, caption";
const VOID = "input, br, hr, img, wbr, col";
/** In a row each new part would push the others, so a row waits until it is whole. Not one as long as a page. */
const LONGEST_ROW_CHARS = 1600;
/** The key of a part is its way through the page. */
const KEY = "data-at";
const FROM_TOP = "data-from-top";
/** Things that glide to a new place at once. */
const MOST_GLIDES = 200;
/** The colours are chosen again while the page is young. After that they stay as they are until it is done. */
const MOST_PAINTS = 6;

/** A length that goes by the height of the window, in a style sheet or on an element. */
const WINDOW_TALL = /\d(?:d|l|s)?v(?:h|max|min)\b|height\s*:\s*100%/;

/** The draft. It sets no colour scheme, as the app sets none and only then what is behind the frame shows through.
 * A canvas is a box as large as it will be, where an engine without scripts would show what is written in it. */
const DRAFT_CSS = `html{overflow:hidden}
:where(canvas){display:inline-block;width:var(--draft-width);aspect-ratio:var(--draft-ratio)}
.draft-words{display:inline-block;width:3.2em;height:.62em;border-radius:4px;background:var(--line-strong);opacity:.8}
:where(.draft-box){min-height:3rem}
.draft-box{border-radius:var(--radius-large);background:var(--raised)}
.draft-over,.draft-over body{background:none!important;box-shadow:none!important;color-scheme:normal!important}
.draft-over body,.draft-over body *{visibility:hidden!important}
.draft-over .draft-words,.draft-over .draft-box{visibility:visible!important}`;

export interface Draft {
  /** Puts in what has been written since. Gives the key of the label for it. */
  write(source: string, isWriting: boolean): string;
  height(): number;
  /** The height of the window that was held for the page, if it never fitted without. */
  window(): number | undefined;
  /** Stops its scenes once everything in them has arrived, and says where they are. */
  holdScenes(): Promise<SceneState[]>;
  /** Gives it the colours and the text size the app has by now. */
  repaint(): void;
  /** The finished page shows now. Only the grey places are left, and fade. */
  leave(): void;
  end(): void;
}

interface DraftOptions {
  /** Lies over the frame. The scenes are drawn in it. */
  layer: HTMLElement;
  isStill: boolean;
  /** The page asks for another height. */
  onHeight: () => void;
}

const sheet = (page: Document, id: string, css: string) => {
  const element = page.createElement("style");
  element.id = id;
  element.textContent = css;
  headOf(page).append(element);
  return element;
};

/** The styles that are whole, in their order. */
function stylesOf({ page, last }: UnfinishedPage): string {
  return [...page.querySelectorAll("style")]
    .map((style) => {
      const text = style === last ? style.textContent!.slice(0, style.textContent!.lastIndexOf("}") + 1) : style.textContent!;
      const media = style.getAttribute("media");
      return media && PLAIN_MEDIA.test(media) ? `@media ${media}{${text}}` : text;
    })
    .join("\n");
}

/** An element of the page, without its children unless asked for, and without all that could act. Null for one that has
 * no place in a drawing: what is in it stands for itself. */
function copy(node: Element, isDeep: boolean): Element | null {
  const holder = node.ownerDocument.createElement("div");
  const clone = node.cloneNode(isDeep) as Element;
  holder.append(clone);
  // The styles of a page are collected and cleaned by themselves.
  for (const style of clone.querySelectorAll("style")) style.remove();
  clean(holder, true);
  dropTraps(holder);
  return clone.parentNode === holder ? clone : null;
}

export function createDraft(frame: HTMLIFrameElement, { layer, isStill, onHeight }: DraftOptions): Draft {
  const page = frame.contentDocument!;
  const view = frame.contentWindow as Window & typeof globalThis;
  const body = bodyOf(page);
  const moves = createMoves(view);
  const own = sheet(page, "draggy-own", "");
  sheet(page, "draggy-draft", DRAFT_CSS);
  const shown = new Set<string>();
  /** What stood in each scene that was never closed, by the key of its place. */
  const unclosed = new Map<string, string>();
  let scenes: SceneLayer | undefined;
  let styles = "";
  let isWindowTall = false;
  let paints = 0;
  let label = "htmlMakesStart";

  /** Grey for what a script fills in later. */
  const fillPlaces = (part: Element, columns: number) => {
    const grey = () => Object.assign(page.createElement("i"), { className: "draft-words" });
    for (const element of [part, ...part.querySelectorAll("*")]) {
      const place = placeOf(element);
      if (place === "words") element.append(grey());
      else if (place === "box" && element.localName === "tbody") {
        // Rows are on their way: three, all alike, under the headings.
        const cells = element.closest("table")?.querySelectorAll("tr:first-child > *").length || columns || 1;
        for (let row = 0; row < 3; row++) {
          const line = page.createElement("tr");
          for (let cell = 0; cell < cells; cell++) line.append(page.createElement("td"));
          for (const cell of line.children) cell.append(grey());
          element.append(line);
        }
      } else if (place === "box") element.classList.add("draft-box");
      if (element.localName === "canvas") {
        const [width, height] = [element.getAttribute("width") || "300", element.getAttribute("height") || "150"];
        (element as HTMLElement).style.setProperty("--draft-width", `${parseFloat(width) || 300}px`);
        (element as HTMLElement).style.setProperty("--draft-ratio", `${parseFloat(width) || 300}/${parseFloat(height) || 150}`);
      }
    }
  };

  /** How a container that is not whole yet has to be treated, so that its parts do not push each other. */
  const holdOf = (container: Element) => {
    const { display, flexDirection, position, alignContent, alignItems } = view.getComputedStyle(container);
    const isRow = /flex/.test(display) && flexDirection.startsWith("row");
    return {
      waits: isRow || (position === "absolute" && /center|end|space/.test(alignContent)),
      startsAtTop: (isRow || /grid/.test(display)) && /center|end/.test(alignItems),
    };
  };

  /** Takes out all that follows this place in its container. */
  const takeBack = (place: Element, key: string) => {
    while (place.nextSibling) place.nextSibling.remove();
    const way = key.slice(0, key.lastIndexOf("/") + 1);
    const indexOf = (other: string) => parseInt(other.slice(way.length));
    for (const other of shown) if (other.startsWith(way) && indexOf(other) > indexOf(key)) shown.delete(other);
  };

  /** A scene has an empty place in the page. It is read for as long as it is written. */
  const addScene = (node: Element, to: Element, key: string, isOpen: boolean) => {
    let place = to.querySelector<HTMLElement>(`:scope > [${KEY}="${key}"]`);
    if (!place) {
      const made = copy(node, false);
      if (!made) return;
      place = page.importNode(made, false) as HTMLElement;
      place.setAttribute(KEY, key);
      to.append(place);
    }
    const isUnclosed = mayGoOn(node);
    if (isUnclosed) node.lastChild!.remove();
    // More of the scene came after all, so what was put below it belongs to the scene or comes again.
    if (unclosed.has(key) && unclosed.get(key) !== node.innerHTML) takeBack(place, key);
    if (isUnclosed) unclosed.set(key, node.innerHTML);
    else unclosed.delete(key);
    if (!isOpen) shown.add(key);
    scenes!.read(place, node, isOpen);
  };

  /** Puts in what is new below this element, and collects it. */
  const add = (reading: UnfinishedPage, from: Element, to: Element, way: string, columns: number, fresh: Element[]) => {
    nodesOf(from).forEach((node, index) => {
      const key = `${way}/${index}`;
      const isOpen = reading.isOpen(node);
      if (node instanceof Text) {
        if (isOpen || shown.has(key)) return;
        shown.add(key);
        if (!node.data.trim()) return to.append(" ");
        const words = page.createElement("draggy-words");
        words.setAttribute(KEY, key);
        words.textContent = node.data;
        to.append(words);
        fresh.push(words);
        return;
      }
      if (!(node instanceof Element) || /^(style|script|link|meta|title|iframe|template)$/.test(node.localName) || shown.has(key)) return;

      if (node.localName === "a-scene") return addScene(node, to, key, isOpen);
      const hasScene = scenes !== undefined && node.querySelector("a-scene") !== null;
      if (hasScene || (node.children.length > 0 && !node.matches(WHOLE))) {
        let container = to.querySelector(`:scope > [${KEY}="${key}"]`) as HTMLElement | null;
        if (!container) {
          const made = copy(node, false);
          if (!made) return add(reading, node, to, key, columns, fresh);
          container = page.importNode(made, false) as HTMLElement;
          container.setAttribute(KEY, key);
          to.append(container);
          const isPicture = container.closest("svg") !== null;
          const hold = isPicture ? null : holdOf(container);
          if (isOpen && !hasScene && hold?.waits && node.innerHTML.length < LONGEST_ROW_CHARS) return container.remove();
          if (isOpen && hold?.startsAtTop) {
            container.setAttribute(FROM_TOP, "");
            container.style.alignItems = "start";
          }
          if (!isStill && !isPicture) moves.open(container);
        }
        if (!isOpen && container.hasAttribute(FROM_TOP)) {
          container.removeAttribute(FROM_TOP);
          container.style.alignItems = (node as HTMLElement).style?.alignItems ?? "";
        }
        add(reading, node, container, key, columns, fresh);
        // Nothing more comes into it, so it is not looked at again.
        if (!isOpen) shown.add(key);
        return;
      }

      // Something still empty may only be the start of it.
      if (isOpen && !node.matches(VOID)) return;
      shown.add(key);
      const made = copy(node, true);
      if (!made) return void (isEmpty(node) || add(reading, node, to, key, columns, fresh));
      const part = page.importNode(made, true);
      fillPlaces(part, columns);
      part.setAttribute(KEY, key);
      to.append(part);
      fresh.push(part);
    });
  };

  /** What stands there glides to its new place when something new needs room. */
  const glide = (before: Map<Element, DOMRect>) => {
    for (const [part, from] of before) {
      if (!part.isConnected) continue;
      const to = part.getBoundingClientRect();
      const around = part.parentElement?.closest(`[${KEY}]`);
      const [aroundFrom, aroundTo] = [around && before.get(around), around?.getBoundingClientRect()];
      const x = from.left - to.left - (aroundFrom && aroundTo ? aroundFrom.left - aroundTo.left : 0);
      const y = from.top - to.top - (aroundFrom && aroundTo ? aroundFrom.top - aroundTo.top : 0);
      if (Math.abs(x) + Math.abs(y) > 1) moves.play(part, [{ transform: `translate(${x}px,${y}px)` }, { transform: "translate(0px,0px)" }], 420, 0, undefined, "add");
    }
  };

  const write: Draft["write"] = (source, isWriting) => {
    const reading = readPage(source, isWriting);
    // The next word comes soon, and with it a place that can be read.
    if (!reading) return label;
    if (!scenes && reading.page.querySelector("a-scene")) {
      page.getElementById("draggy-own")!.before(Object.assign(page.createElement("style"), { textContent: sceneCss() }));
      scenes = createSceneLayer(layer, isStill);
    }
    const written = bodyOf(reading.page);
    isWindowTall = WINDOW_TALL.test(source);
    const css = stylesOf(reading);
    const isRestyled = css !== styles;
    const parts = isStill ? [] : [...page.querySelectorAll(`[${KEY}]`)].filter((part) => !part.parentElement?.closest("svg")).slice(0, MOST_GLIDES);
    const before = new Map(parts.map((part) => [part, part.getBoundingClientRect()]));
    if (isRestyled) own.textContent = pageCss((styles = css));
    for (const { name, value } of copy(bodyStand(reading.page), false)?.attributes ?? []) {
      if (body.getAttribute(name) !== value) body.setAttribute(name, value);
    }

    const fresh: Element[] = [];
    add(reading, written, body, "", written.querySelectorAll("thead tr:first-child > *").length, fresh);
    if (scenes) unstackScenes(page);
    if (fresh.length > 0 && (isRestyled || paints < MOST_PAINTS)) {
      paints += 1;
      paintDrawing(page);
      scenes?.repaint();
    }
    glide(before);
    scenes?.follow();
    if (!isStill) {
      const gap = Math.min(50, 340 / Math.max(1, fresh.length));
      fresh.forEach((part, index) => {
        // What lies on others comes after them.
        const liesOnTop = fresh.length > 1 && view.getComputedStyle(part).position === "absolute";
        moves.arrive(part, index * gap + (liesOnTop ? 260 : 0));
      });
    }
    return (label = labelOf(reading));
  };

  // The page can change its height by itself, when its font has come for example.
  const observer = new ResizeObserver(() => {
    // A size changed in here would be told a picture late, which the engine calls an error.
    requestAnimationFrame(() => scenes?.follow());
    onHeight();
  });
  observer.observe(body);

  return {
    write,
    height: () => {
      if (body.childNodes.length === 0 || !view.innerWidth) return 0;
      fitTables(page);
      // A page as tall as its window has to be measured in one.
      return isWindowTall ? drawingHeight(frame) : Math.ceil(rootOf(page).getBoundingClientRect().height);
    },
    window: () => heldWindow(page),
    holdScenes: async () => (await scenes?.hold()) ?? [],
    repaint() {
      paintDrawing(page);
      scenes?.repaint();
    },
    leave() {
      moves.finish();
      rootOf(page).classList.add("draft-over");
      const width = Math.max(1, view.innerWidth);
      for (const place of page.querySelectorAll(".draft-words, .draft-box")) {
        const isBox = place.classList.contains("draft-box");
        const delay = place.closest("td") ? 0 : 40 + (place.getBoundingClientRect().left / width) * 300;
        place.animate([{ opacity: isBox ? 1 : 0.8 }, { opacity: 0 }], { duration: isStill ? 0 : isBox ? 320 : 120, delay: isStill ? 0 : delay, easing: "linear", fill: "both" });
      }
    },
    end() {
      observer.disconnect();
      scenes?.end();
    },
  };
}

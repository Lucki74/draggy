import type { Play } from "./moves";

/** A script's canvas draws itself stroke by stroke. What the script draws at the start is written down, drawn again over
 * the canvas in the same order, and then the page's own canvas shows. */

/** A page that draws for ever must not fill the memory before anybody sees it. */
const MOST_CALLS = 120_000;
const DRAWS = /^(fill|stroke|fillRect|strokeRect|fillText|strokeText|drawImage|putImageData|clearRect)$/;

type Context = CanvasRenderingContext2D;
/** One line of the script: a method with its arguments, or a property with its value. */
type Call = { name: string; values: unknown[]; isDraw: boolean } | { name: string; value: unknown };

export interface Drawing {
  canvas: HTMLCanvasElement;
  /** Lies over the canvas while it is drawn again. */
  cover: HTMLCanvasElement;
  calls: Call[];
  /** Where the last whole picture starts. A page that moves has drawn a few by now. */
  start: number;
}

export interface CanvasReplay {
  /** Call it when the page's scripts have run. From then on the page draws for itself again. */
  stop(): Drawing[];
  /** Draws them again. Many strokes take no longer than a few. */
  play(drawings: Drawing[], layer: Element, play: Play): void;
}

const isDraw = (call: Call) => "values" in call && call.isDraw;

function wipesAll(call: Call, canvas: HTMLCanvasElement, place: DOMRect): boolean {
  if (!("values" in call) || !/^(clearRect|fillRect)$/.test(call.name)) return false;
  const [left, top, width, height] = call.values as number[];
  // A page that scales its canvas for a sharp screen counts in the pixels of the page.
  const [wholeWidth, wholeHeight] = [Math.min(canvas.width, place.width || canvas.width), Math.min(canvas.height, place.height || canvas.height)];
  return left <= 0 && top <= 0 && width >= wholeWidth - 1 && height >= wholeHeight - 1;
}

function repeat(context: Context, call: Call): void {
  try {
    if ("values" in call) (Reflect.get(context, call.name) as (...values: unknown[]) => void).apply(context, call.values);
    else Reflect.set(context, call.name, call.value);
  } catch {
    // silent-ok: what the page itself could not draw is left out here too.
  }
}

/** Call it before the page's own scripts: it listens in on every canvas from then on. */
export function recordCanvases(milliseconds = 1700): CanvasReplay {
  // A page may give its own variables these names, so they are taken before it runs.
  const { document, performance, requestAnimationFrame, getComputedStyle } = window;
  const prototype = CanvasRenderingContext2D.prototype;
  const originals: [owner: object, name: string, property: PropertyDescriptor][] = [];
  const recorded = new Map<Context, Call[]>();

  const record = (context: Context, call: Call) => {
    const calls = recorded.get(context) ?? [];
    recorded.set(context, calls);
    if (calls.length < MOST_CALLS) calls.push(call);
  };

  // A canvas that gets a size is empty again, with its colours and scales as at the start.
  for (const name of ["width", "height"]) {
    const original = Object.getOwnPropertyDescriptor(HTMLCanvasElement.prototype, name)!;
    originals.push([HTMLCanvasElement.prototype, name, original]);
    Object.defineProperty(HTMLCanvasElement.prototype, name, {
      ...original,
      set(this: HTMLCanvasElement, value: unknown) {
        for (const context of recorded.keys()) if (context.canvas === this) recorded.delete(context);
        Reflect.apply(original.set!, this, [value]);
      },
    });
  }
  for (const name of Object.getOwnPropertyNames(prototype)) {
    const original = Object.getOwnPropertyDescriptor(prototype, name);
    if (!original || name === "constructor" || name === "canvas") continue;
    const { value: method, set } = original;
    if (typeof method === "function") {
      originals.push([prototype, name, original]);
      Object.defineProperty(prototype, name, {
        ...original,
        value(this: Context, ...values: unknown[]) {
          record(this, { name, values, isDraw: DRAWS.test(name) });
          return Reflect.apply(method, this, values);
        },
      });
    } else if (set) {
      originals.push([prototype, name, original]);
      Object.defineProperty(prototype, name, {
        ...original,
        set(this: Context, value: unknown) {
          record(this, { name, value });
          Reflect.apply(set, this, [value]);
        },
      });
    }
  }

  const makeCover = (canvas: HTMLCanvasElement, place: DOMRect) => {
    const cover = document.createElement("canvas");
    const { borderRadius, background } = getComputedStyle(canvas);
    cover.width = canvas.width;
    cover.height = canvas.height;
    cover.setAttribute("aria-hidden", "true");
    // The page's own rules for a canvas must not reach the cover.
    cover.style.cssText = "all:initial;position:absolute;box-sizing:border-box;pointer-events:none";
    const [left, top] = [place.left + window.scrollX, place.top + window.scrollY];
    Object.assign(cover.style, { borderRadius, background, left: `${left}px`, top: `${top}px`, width: `${place.width}px`, height: `${place.height}px` });
    return cover;
  };

  const stop: CanvasReplay["stop"] = () => {
    for (const [owner, name, original] of originals) Object.defineProperty(owner, name, original);
    const drawings: Drawing[] = [];
    for (const [{ canvas }, calls] of recorded) {
      // A 3D scene draws itself, and its picture was there already while it was written.
      if (!canvas.isConnected || !canvas.width || !calls.some(isDraw) || canvas.closest("a-scene")) continue;
      const place = canvas.getBoundingClientRect();
      const start = calls.slice(0, -2).findLastIndex((call) => wipesAll(call, canvas, place));
      drawings.push({ canvas, cover: makeCover(canvas, place), calls, start: Math.max(0, start) });
    }
    recorded.clear();
    return drawings;
  };

  const playOne = ({ canvas, cover, calls, start }: Drawing, layer: Element, play: Play) => {
    const context = cover.getContext("2d");
    if (!context) return;
    layer.append(cover);
    const hidden = play(canvas, [{ opacity: 0 }, { opacity: 0 }], milliseconds + 120);
    const strokes = calls.slice(start).filter(isDraw).length;
    const begin = performance.now();
    let next = 0;
    let drawn = 0;
    const drawUntil = (wanted: number) => {
      for (; next < calls.length && drawn < wanted; next += 1) {
        // Of the earlier pictures only the settings count: colours, fonts and where the pen stands.
        if (isDraw(calls[next]) && next < start) continue;
        repeat(context, calls[next]);
        if (isDraw(calls[next])) drawn += 1;
      }
    };
    const step = () => {
      if (!cover.isConnected) return;
      const progress = Math.min(1, (performance.now() - begin) / milliseconds);
      drawUntil(progress < 1 ? strokes * (1 - (1 - progress) ** 2.2) : Infinity);
      if (progress < 1) {
        requestAnimationFrame(step);
        return;
      }
      const remove = () => cover.remove();
      play(cover, [{ opacity: 1 }, { opacity: 0 }], 160).finished.then(remove, remove);
      hidden.finish();
    };
    step();
  };

  return { stop, play: (drawings, layer, play) => drawings.forEach((drawing) => playOne(drawing, layer, play)) };
}

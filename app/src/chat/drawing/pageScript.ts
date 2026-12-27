import { recordCanvases } from "./canvasReplay";
import { createMoves } from "./moves";
import { FILLED, GROWS } from "./places";

/** Runs in the finished page before the page's own scripts. What they filled in arrives once, then all of this is gone,
 * and the page is as it was written. */

/** The arrival has ended by then, whatever the page does. */
const LONGEST_WITH_CANVAS = 2000;
const LONGEST = 700;
const TOUCHES = ["pointerdown", "keydown", "input", "wheel"];

export interface PageSetup {
  /** The user wants no motion. */
  isStill: boolean;
}

const takeMarked = (document: Document, mark: string) => {
  const marked = [...document.querySelectorAll<HTMLElement | SVGElement>(`[${mark}]`)];
  for (const element of marked) element.removeAttribute(mark);
  return marked;
};

export function startPage({ isStill }: PageSetup): void {
  // A page may give its own variables these names, so they are taken before it runs.
  const { document, parent: app, setTimeout, requestAnimationFrame, addEventListener, removeEventListener } = window;
  const replay = isStill ? null : recordCanvases();
  const tell = (type: "ready" | "started" | "touched") => app.postMessage({ type }, "*");

  const start = () => {
    const drawings = replay?.stop() ?? [];
    const filled = takeMarked(document, FILLED);
    const bars = takeMarked(document, GROWS);
    const page = document.body.getBoundingClientRect();
    /** What stands further right comes a little later. */
    const delayAt = (place: DOMRect) => 60 + Math.max(0, Math.min(1, (place.left - page.left) / Math.max(1, page.width))) * 290;

    const animate = () => {
      const moves = createMoves(window);
      const layer = document.createElement("div");
      layer.setAttribute("aria-hidden", "true");
      layer.style.cssText = "position:absolute;left:0;top:0;pointer-events:none;contain:layout style";
      document.documentElement.append(layer);
      replay?.play(drawings, layer, moves.play);

      for (const element of filled) {
        if (!element.isConnected || drawings.some(({ canvas }) => canvas === element)) continue;
        const pictures = element.localName === "svg" ? [element] : [...element.querySelectorAll("svg")];
        if (pictures.length) pictures.forEach((picture) => moves.drawShapes(picture, delayAt));
        else if (element.localName !== "canvas" && element.children.length) moves.arrive(element, 40, { mayChange: false });
        else moves.play(element, [{ opacity: 0 }, { opacity: 1 }], 280, delayAt(element.getBoundingClientRect()), "linear");
      }
      // A box the script gave a length grows from where it stands.
      for (const bar of bars) {
        const { width, height } = bar.style;
        const place = bar.getBoundingClientRect();
        if ((!width && !height) || place.width <= 1 || place.height <= 1) continue;
        const [transform, transformOrigin] = height && !width ? ["scaleY(0)", "50% 100%"] : ["scaleX(0)", "0 50%"];
        moves.play(bar, [{ transform, transformOrigin }, { transform: "none", transformOrigin }], 420, 60);
      }

      const end = () => {
        moves.finish();
        layer.remove();
        for (const type of TOUCHES) removeEventListener(type, touch, true);
      };
      // Whoever uses the page wants the page and not the show.
      const touch = () => {
        end();
        tell("touched");
      };
      for (const type of TOUCHES) addEventListener(type, touch, true);
      setTimeout(end, drawings.length ? LONGEST_WITH_CANVAS : LONGEST);
    };

    const go = (event: MessageEvent) => {
      if (event.source !== app || event.data?.type !== "go") return;
      removeEventListener("message", go);
      if (!isStill) animate();
      tell("started");
    };
    addEventListener("message", go);
    tell("ready");
  };

  // Two pictures later a page has also drawn what it draws in its first animation frame.
  addEventListener("load", () => requestAnimationFrame(() => requestAnimationFrame(start)), { once: true });
}

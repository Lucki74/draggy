import { createPointPainter, type PointPainter } from "./pointPainter";
import type { Stage } from "./stage";
import { createWebglPainter, type Scenery, type WebglPainter } from "./webglPainter";

/** The canvas of a scene. A window has only sixteen WebGL contexts, so a scene out of view keeps its picture and gives
 * its context back. */

const FILLS = "position:absolute;inset:0;width:100%;height:100%;display:block";
const MOST_POINTS_PER_PIXEL = 2;
/** A context that is lost again and again is a graphics card in trouble. Then the scene is drawn without it. */
const MOST_LOSSES = 2;

export interface Surface {
  paint(scenery: Scenery, isMoving: boolean, wasSlow: boolean): void;
  holdsContext(): boolean;
  /** Whether it shows a picture that no context stands behind. */
  isResting(): boolean;
  rest(): void;
  release(): void;
}

export function createSurface(stage: Stage, room: HTMLElement, patience?: number): Surface {
  const { view } = stage;
  const { document } = view;
  let canvas: HTMLCanvasElement | null = null;
  let painter: WebglPainter | null = null;
  let pointPainter: PointPainter | null = null;
  let losses = 0;

  const replaceCanvas = () => {
    const next = document.createElement("canvas");
    next.style.cssText = FILLS;
    canvas?.remove();
    room.prepend(next);
    canvas = next;
    return next;
  };

  const openPainter = () => {
    if (painter || pointPainter) return;
    const own = replaceCanvas();
    const gl = losses > MOST_LOSSES ? null : own.getContext("webgl2", { antialias: true, alpha: true, premultipliedAlpha: true });
    const opened = gl && createWebglPainter(gl, patience);
    if (!opened) {
      // A canvas that was asked for WebGL gives no other context.
      if (gl) replaceCanvas();
      pointPainter = createPointPainter(document, patience);
      return;
    }
    painter = opened;
    stage.areShadowsOld = true;
    own.addEventListener("webglcontextlost", (event) => {
      event.preventDefault();
      if (painter !== opened) return;
      painter = null;
      losses += 1;
      stage.wake();
    });
  };

  const releasePainter = () => {
    const last = painter;
    painter = null;
    last?.release();
  };

  const paint = (scenery: Scenery, isMoving: boolean, wasSlow: boolean) => {
    openPainter();
    if (!canvas) return;
    const scale = Math.min(MOST_POINTS_PER_PIXEL, view.devicePixelRatio || 1);
    const [width, height] = [Math.round(stage.width * scale), Math.round(stage.height * scale)];
    if (canvas.width !== width || canvas.height !== height) Object.assign(canvas, { width, height });
    if (!painter) {
      pointPainter?.paint(canvas, stage, scenery.light, isMoving);
      return;
    }
    if (painter.paint(stage, scenery, wasSlow)) return;
    // Drawn by the processor, and too much for it. Without WebGL a picture gets as coarse as it must.
    releasePainter();
    losses = Infinity;
    paint(scenery, isMoving, wasSlow);
  };

  return {
    paint,
    holdsContext: () => painter !== null,
    isResting: () => canvas !== null && !painter && !pointPainter,
    rest() {
      if (!painter || !canvas) return;
      const shown = canvas;
      const picture = document.createElement("canvas");
      Object.assign(picture, { width: shown.width, height: shown.height });
      picture.style.cssText = FILLS;
      picture.getContext("2d")?.drawImage(shown, 0, 0);
      releasePainter();
      shown.replaceWith(picture);
      canvas = picture;
    },
    release() {
      releasePainter();
      canvas?.remove();
    },
  };
}

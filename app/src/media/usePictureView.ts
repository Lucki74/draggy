import { useEffect, useLayoutEffect, useState } from "react";
import { clampPan, clampScale, fitScale, wheelFactor, zoomAt, type Size, type View } from "../ui/imageView";

const KEY_STEP = 1.25;
const PAN_STEP = 60;
const NOTHING: Size = { width: 0, height: 0 };

/** Zoom and pan of the picture on the stage, the element given to `setStage`. Fitted, it stays so through a resize.
 * `fills` lets it grow past its own size. */
export function usePictureView(natural: Size, zooms: boolean, fills: boolean) {
  const [stage, setStage] = useState<HTMLElement | null>(null);
  const [box, setBox] = useState<Size>(NOTHING);
  const [moved, setMoved] = useState<View | null>(null);
  // A step from a key or a button glides; the wheel and a drag follow the hand.
  const [glides, setGlides] = useState(false);
  // Nought until the stage is measured, so that nothing grows towards a size that isn't the real one.
  const fit = !box.width
    ? 0
    : fills && natural.width && natural.height
      ? clampScale(Math.min(box.width / natural.width, box.height / natural.height))
      : fitScale(natural, box);
  const view = moved ?? { scale: fit, x: 0, y: 0 };

  useLayoutEffect(() => {
    if (!stage) return;
    const measure = () => {
      const { width, height } = stage.getBoundingClientRect();
      setBox({ width, height });
    };
    measure();
    window.addEventListener("resize", measure);
    return () => window.removeEventListener("resize", measure);
  }, [stage]);

  /** Zooms about a point of the window, or about the middle without one. */
  const zoomBy = (factor: number, at?: { clientX: number; clientY: number }) => {
    const rect = stage?.getBoundingClientRect();
    const anchor = at && rect ? { x: at.clientX - rect.left - rect.width / 2, y: at.clientY - rect.top - rect.height / 2 } : { x: 0, y: 0 };
    setMoved((was) => zoomAt(was ?? { scale: fit, x: 0, y: 0 }, factor, anchor, natural, box));
  };
  const panTo = (from: View, x: number, y: number) => setMoved(clampPan({ ...from, x: from.x + x, y: from.y + y }, natural, box));
  const glideTo = (move: () => void) => () => {
    setGlides(true);
    move();
  };
  const zoomIn = glideTo(() => zoomBy(KEY_STEP));
  const zoomOut = glideTo(() => zoomBy(1 / KEY_STEP));
  const showFit = glideTo(() => setMoved(null));
  const showActual = glideTo(() => setMoved({ scale: 1, x: 0, y: 0 }));

  // By hand, because React's wheel listener is passive and could not keep the page behind from scrolling.
  useEffect(() => {
    if (!stage || !zooms) return;
    const wheel = (event: WheelEvent) => {
      event.preventDefault();
      setGlides(false);
      zoomBy(wheelFactor(event.deltaY), event);
    };
    stage.addEventListener("wheel", wheel, { passive: false });
    return () => stage.removeEventListener("wheel", wheel);
  });

  /** Answers a key for the picture. Returns whether it did. */
  const press = (key: string): boolean => {
    const arrows: Record<string, [number, number]> = {
      ArrowLeft: [PAN_STEP, 0],
      ArrowRight: [-PAN_STEP, 0],
      ArrowUp: [0, PAN_STEP],
      ArrowDown: [0, -PAN_STEP],
    };
    if (key === "+" || key === "=") zoomIn();
    else if (key === "-" || key === "_") zoomOut();
    else if (key === "0") showFit();
    else if (key === "1") showActual();
    else if (arrows[key] && view.scale > fit) glideTo(() => panTo(view, ...arrows[key]))();
    else return false;
    return true;
  };

  /** The latest press on the stage. One that moved the picture ends in a click, which must not count as one. */
  const [hold, setHold] = useState<{ x: number; y: number; from: View; down: boolean; moved: boolean } | null>(null);
  const letGo = () => setHold((was) => was && { ...was, down: false });
  const drag = {
    onPointerDown: (event: React.PointerEvent) =>
      setHold({ x: event.clientX, y: event.clientY, from: view, down: event.button === 0, moved: false }),
    onPointerMove: (event: React.PointerEvent) => {
      if (!hold?.down) return;
      const x = event.clientX - hold.x;
      const y = event.clientY - hold.y;
      if (!hold.moved) {
        if (Math.abs(x) + Math.abs(y) <= 3) return;
        // Held only now: a held pointer would turn a plain click on the picture into one on the stage.
        event.currentTarget.setPointerCapture?.(event.pointerId);
        setGlides(false);
        setHold({ ...hold, moved: true });
      }
      panTo(hold.from, x, y);
    },
    onPointerUp: letGo,
    onPointerCancel: letGo,
  };
  const dragged = Boolean(hold?.moved);

  /** Fitted at once, for the next picture. */
  const reset = () => {
    setGlides(false);
    setMoved(null);
  };

  return { setStage, view, fit, fitted: !moved, glides, dragging: dragged && hold?.down, dragged, drag, press, reset, zoomIn, zoomOut, showFit, showActual };
}

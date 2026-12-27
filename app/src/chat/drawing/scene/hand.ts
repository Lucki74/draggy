import { type Camera, lowestPitch, HIGHEST_PITCH, tiltTo, zoomTo } from "./camera";
import type { Labels } from "./labels";
import { clamp, mix } from "./numbers";
import type { Pointing } from "./pointing";
import type { Stage } from "./stage";

/** Turns a scene with a mouse, a finger or the keys, and gives clicks to its shapes. */

/** Radians for each pixel. */
const TURN = 0.0085;
const TILT = 0.0065;
/** A press that moved less than this many pixels is a click. */
const CLICK = 5;
/** Longer without a move, and the hand has stopped before it let go. */
const STOPPED = 80;
const PIXELS_PER_LINE = 16;

const KEYS = new Map<string, [turn: number, tilt: number]>([
  ["ArrowLeft", [-1, 0]],
  ["ArrowRight", [1, 0]],
  ["ArrowUp", [0, 1]],
  ["ArrowDown", [0, -1]],
]);

export interface Hand {
  isHolding(): boolean;
  /** Turns the camera on after the hand has let go. Says whether it still moves. */
  coast(seconds: number): boolean;
}

interface Hold {
  x: number;
  y: number;
  time: number;
  distance: number;
  wasPinched: boolean;
}

/** `onTouch` is called when somebody takes the scene: from then on nothing moves the view by itself. */
export function createHand(surface: HTMLElement, stage: Stage, camera: Camera, labels: Labels, pointing: Pointing, onTouch: () => void): Hand {
  const { view } = stage;
  const { performance } = view;
  const fingers = new Map<number, { x: number; y: number }>();
  let hold: Hold | null = null;
  let pinch = 0;
  let isShapeClicked = false;

  const holdAt = ({ clientX, clientY }: PointerEvent, distance = 0): Hold => ({ x: clientX, y: clientY, time: performance.now(), distance, wasPinched: false });
  const hitAt = ({ clientX, clientY }: MouseEvent) => {
    const box = surface.getBoundingClientRect();
    return pointing.shapeAt(clientX - box.left, clientY - box.top);
  };
  const stop = () => {
    camera.spin = camera.tilt = 0;
  };

  const turn = (held: Hold, event: PointerEvent) => {
    const [right, down] = [event.clientX - held.x, event.clientY - held.y];
    const now = performance.now();
    const seconds = Math.max(4, now - held.time) / 1000;
    camera.yaw -= right * TURN;
    tiltTo(camera, stage, camera.pitch + down * TILT);
    camera.spin = mix(camera.spin, (-right * TURN) / seconds, 0.4);
    camera.tilt = mix(camera.tilt, (down * TILT) / seconds, 0.4);
    Object.assign(held, { x: event.clientX, y: event.clientY, time: now, distance: held.distance + Math.abs(right) + Math.abs(down) });
  };
  const pinchWith = ([one, other]: { x: number; y: number }[]) => {
    const distance = Math.hypot(one.x - other.x, one.y - other.y);
    if (pinch) zoomTo(camera, (camera.zoom * distance) / pinch);
    pinch = distance;
    if (hold) hold.wasPinched = true;
  };

  const release = (event: PointerEvent) => {
    fingers.delete(event.pointerId);
    if (!hold) return;
    if (fingers.size) {
      hold.wasPinched = true;
      return;
    }
    const isClick = hold.distance < CLICK && !hold.wasPinched;
    if (isClick || performance.now() - hold.time > STOPPED) stop();
    hold = null;
    pinch = 0;
    surface.style.cursor = "grab";
    if (event.type === "pointerup") {
      const hit = hitAt(event);
      if (isClick) click(hit);
      if (event.pointerType === "mouse") labels.point(hit?.shape ?? null);
    }
    stage.wake();
  };
  /** The event has the form A-Frame gives it. */
  const click = (hit: ReturnType<Pointing["shapeAt"]>) => {
    isShapeClicked = hit !== null;
    if (!hit) return;
    const [x, y, z] = hit.place;
    hit.shape.element.dispatchEvent(new view.CustomEvent("click", { bubbles: true, detail: { copy: hit.shape.copy, intersection: { point: { x, y, z } } } }));
  };

  surface.addEventListener("pointerdown", (event) => {
    if (event.button !== 0) return;
    fingers.set(event.pointerId, { x: event.clientX, y: event.clientY });
    surface.setPointerCapture(event.pointerId);
    hold = holdAt(event);
    stop();
    onTouch();
    surface.style.cursor = "grabbing";
    labels.point(null);
    stage.wake();
  });
  surface.addEventListener("pointermove", (event) => {
    // The button was let go outside of the window.
    if (hold && !event.buttons) release(event);
    if (fingers.has(event.pointerId)) fingers.set(event.pointerId, { x: event.clientX, y: event.clientY });
    if (fingers.size > 1) pinchWith([...fingers.values()]);
    else if (hold?.wasPinched) {
      // One finger is left: it goes on from where it is.
      pinch = 0;
      hold = holdAt(event, CLICK);
    } else if (hold) turn(hold, event);
    else {
      const shape = hitAt(event)?.shape ?? null;
      const isButton = shape?.element instanceof view.HTMLElement && (shape.element.onclick !== null || shape.element.hasAttribute("data-click"));
      surface.style.cursor = isButton ? "pointer" : "grab";
      labels.point(shape);
      return;
    }
    stage.wake();
  });
  surface.addEventListener("pointerup", release);
  surface.addEventListener("pointercancel", release);
  surface.addEventListener("pointerleave", () => labels.point(null));
  // The click of a shape comes from the shape. The one of the canvas would be a second one.
  surface.addEventListener("click", (event) => {
    if (isShapeClicked) event.stopPropagation();
    isShapeClicked = false;
  });
  // Only with Ctrl or a pinch: the wheel belongs to the chat.
  surface.addEventListener(
    "wheel",
    (event) => {
      if (!event.ctrlKey) return;
      event.preventDefault();
      onTouch();
      const pixels = event.deltaY * (event.deltaMode ? PIXELS_PER_LINE : 1);
      zoomTo(camera, camera.zoom * Math.exp(-clamp(pixels * 0.01, -0.2, 0.2)));
      stage.wake();
    },
    { passive: false },
  );
  surface.addEventListener("dblclick", () => {
    zoomTo(camera, 1);
    stage.wake();
  });
  surface.addEventListener("keydown", (event) => {
    const way = KEYS.get(event.key);
    if (event.key === "+") zoomTo(camera, camera.zoom * 1.15);
    else if (event.key === "-") zoomTo(camera, camera.zoom * 0.87);
    else if (!way) return;
    else [camera.spin, camera.tilt] = [way[0] * 1.6, way[1] * 1.2];
    onTouch();
    event.preventDefault();
    stage.wake();
  });

  return {
    isHolding: () => hold !== null,
    coast(seconds) {
      if (hold || Math.abs(camera.spin) + Math.abs(camera.tilt) <= 0.01) return false;
      camera.yaw += camera.spin * seconds;
      camera.pitch = clamp(camera.pitch + camera.tilt * seconds, lowestPitch(stage), HIGHEST_PITCH);
      camera.spin *= Math.exp(-seconds * 3.2);
      camera.tilt *= Math.exp(-seconds * 5);
      return true;
    },
  };
}

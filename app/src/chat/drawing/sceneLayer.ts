import type { Scene, SceneState } from "./scene";
import { swallowed } from "../../logger";
import { EMPTY } from "./scene/marks";

/** Draws the scenes of a page that cannot draw them itself: one that is still written, or one whose scripts are off. The
 * app draws each of them over its empty place in the frame. */

/** The last shapes have arrived by then. */
const LONGEST_ARRIVAL = 2500;

export interface SceneLayer {
  /** Shows what is written of a scene so far over its place. */
  read(place: HTMLElement, element: Element, isWriting: boolean): void;
  /** Shows a scene that is whole: where its draft was, or as it ends. */
  show(place: HTMLElement, element: Element, state: SceneState | undefined): Promise<void>;
  /** The scenes go on. Nothing lies over them any more. */
  begin(): void;
  /** Lays the scenes over their places again. */
  follow(): void;
  /** Waits until everything has arrived, and stops there. Says where each scene is, in their order in the page. */
  hold(): Promise<SceneState[]>;
  repaint(): void;
  end(): void;
}

export function createSceneLayer(layer: HTMLElement, isStill: boolean, lightComes = !isStill): SceneLayer {
  let engine: typeof import("./scene") | undefined;
  const loading = import("./scene").then((loaded) => {
    engine = loaded;
  });
  const scenes = new Map<HTMLElement, { host: HTMLElement; scene: Scene }>();
  /** What was written before the engine was there. */
  const early = new Map<HTMLElement, () => void>();
  let isAsked = false;
  let hasEnded = false;

  const lay = () => {
    for (const [place, { host }] of scenes) {
      const view = place.ownerDocument.defaultView;
      // The frame may have gone a moment before its scenes.
      if (!view) return;
      const { left, top } = place.getBoundingClientRect();
      const { borderRadius, fontFamily } = view.getComputedStyle(place);
      const [x, y] = [left + place.clientLeft, top + place.clientTop];
      host.style.cssText = `position:absolute;left:${x}px;top:${y}px;width:${place.clientWidth}px;height:${place.clientHeight}px;border-radius:${borderRadius}`;
      host.style.fontFamily = fontFamily.replace(/\bDraggy\b/, "var(--font-sans)");
    }
  };
  /** A place may glide for a moment when something new needs room. */
  const isGliding = () =>
    [...scenes.keys()].some((place) =>
      place.ownerDocument.getAnimations?.().some(({ playState, effect }) => playState === "running" && (effect as KeyframeEffect).target?.contains(place)),
    );
  const follow = () => {
    lay();
    if (isAsked || hasEnded || !isGliding()) return;
    isAsked = true;
    requestAnimationFrame(() => {
      isAsked = false;
      follow();
    });
  };

  const sceneAt = (place: HTMLElement, state?: SceneState): Scene => {
    const there = scenes.get(place);
    if (there) return there.scene;
    const host = layer.appendChild(document.createElement("div"));
    // The engine reads it out to people who cannot see the scene.
    host.title = place.title;
    const scene = engine!.createScene({ host, colours: place, isStill, lightComes, state });
    scenes.set(place, { host, scene });
    follow();
    return scene;
  };

  const readInto = (place: HTMLElement, element: Element, isWriting: boolean, state?: SceneState): Scene => {
    const scene = sceneAt(place, state);
    scene.read(element, isWriting);
    // A scene with nothing in it is one line of text, which the frame writes.
    const title = scenes.get(place)!.host.getAttribute(EMPTY);
    if (title === null) place.removeAttribute(EMPTY);
    else place.setAttribute(EMPTY, title);
    return scene;
  };

  loading.then(() => {
    if (!hasEnded) early.forEach((read) => read());
    early.clear();
  }, swallowed("widgets", "the drawing goes without its scene"));

  return {
    read(place, element, isWriting) {
      if (engine) readInto(place, element, isWriting);
      else early.set(place, () => void readInto(place, element, isWriting));
    },
    async show(place, element, state) {
      await loading;
      if (hasEnded) return;
      const scene = readInto(place, element, false, state);
      scene.listen();
      if (state) scene.takeOver(state);
      else scene.stand();
    },
    begin: () => scenes.forEach(({ scene }) => scene.begin()),
    follow,
    async hold() {
      // Without the engine the page still takes its place, and has its own.
      await Promise.allSettled([loading]);
      const inOrder = [...scenes].sort(([one], [other]) => (one.compareDocumentPosition(other) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1)).map(([, { scene }]) => scene);
      const wait = Math.min(LONGEST_ARRIVAL, Math.max(0, ...inOrder.map((scene) => scene.waiting())));
      if (wait > 0) await new Promise((resolve) => setTimeout(resolve, wait));
      return inOrder.map((scene) => {
        scene.hold();
        return scene.state();
      });
    },
    repaint: () => scenes.forEach(({ scene }) => scene.repaint()),
    end() {
      hasEnded = true;
      for (const { host, scene } of scenes.values()) {
        scene.end();
        host.remove();
      }
      scenes.clear();
    },
  };
}

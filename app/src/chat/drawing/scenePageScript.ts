import { standInForAframe } from "./aframe";
import { startPage as startPlainPage, type PageSetup } from "./pageScript";
import { createScene, type Scene, type SceneState } from "./scene";
import { OWN } from "./scene/marks";
import { unstackScenes } from "./unstackScenes";

/** The page script for a page with `<a-scene>`. It draws the scenes and hears what the page's own scripts change in them. */

/** Reads a scene again when the page's scripts have changed it. Our own canvas and names in it are not theirs. */
function watch(element: Element, scene: Scene): MutationObserver {
  const isOwn = (node: Node) => {
    const nearest = node instanceof Element ? node : node.parentElement;
    return nearest?.closest(`[${OWN}=""]`) != null;
  };
  let isAsked = false;
  const observer = new MutationObserver((changes) => {
    const areOwn = changes.every(({ target, addedNodes, removedNodes }) => {
      // We only ever put something into a scene. What is taken out of it, a script took out.
      return isOwn(target) || (addedNodes.length > 0 && !removedNodes.length && [...addedNodes].every(isOwn));
    });
    if (isAsked || areOwn) return;
    isAsked = true;
    // All changes of one script are read together.
    queueMicrotask(() => {
      isAsked = false;
      scene.read(element, false);
    });
  });
  observer.observe(element, { subtree: true, childList: true, attributes: true, characterData: true });
  return observer;
}

export interface ScenePageSetup extends PageSetup {
  /** The page takes the place of its draft. If not, its scenes are complete at once. */
  arrives: boolean;
}

export function startPage({ isStill, arrives }: ScenePageSetup): void {
  const { parent: app } = window;
  const open = new Map<HTMLElement, { scene: Scene; observer: MutationObserver }>();
  /** In the order in which the app has their copies. */
  let first: HTMLElement[] = [];
  standInForAframe(window);

  const openScene = (element: HTMLElement, state: SceneState | null, stands: boolean) => {
    const scene = createScene({ host: element, isStill, state });
    scene.read(element, false);
    scene.listen();
    if (stands) scene.stand();
    open.set(element, { scene, observer: watch(element, scene) });
  };
  /** Scripts take whole scenes away and bring new ones. One in the place of another is seen from where that one was. */
  const compare = () => {
    const left: SceneState[] = [];
    for (const [element, { scene, observer }] of open) {
      if (element.isConnected) continue;
      left.push(scene.state());
      observer.disconnect();
      scene.end();
      open.delete(element);
    }
    for (const element of document.querySelectorAll<HTMLElement>("a-scene")) if (!open.has(element)) openScene(element, left.shift() ?? null, true);
  };

  addEventListener("message", ({ source, data }: MessageEvent) => {
    if (source !== app) return;
    if (data?.type === "looks") for (const { scene } of open.values()) scene.repaint();
    if (data?.type === "clear") for (const { scene } of open.values()) scene.begin();
    if (data?.type !== "go") return;
    const states: (SceneState | null)[] = Array.isArray(data.scenes) ? data.scenes : [];
    first.forEach((element, index) => states[index] && open.get(element)?.scene.takeOver(states[index]));
  });
  // Before the page says that it is ready, its scenes stand.
  addEventListener(
    "load",
    () => {
      unstackScenes(document);
      first = [...document.querySelectorAll<HTMLElement>("a-scene")];
      for (const element of first) openScene(element, null, !arrives);
      new MutationObserver(compare).observe(document, { subtree: true, childList: true });
    },
    { once: true },
  );
  if (arrives) startPlainPage({ isStill });
}

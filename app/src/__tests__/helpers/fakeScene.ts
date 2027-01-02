import { vi } from "vitest";
import type { Palette } from "../../chat/drawing/scene/colors";
import { createReader } from "../../chat/drawing/scene/reading";
import { measureRoom } from "../../chat/drawing/scene/rooms";
import type { Shape } from "../../chat/drawing/scene/shape";
import { createStage, type Stage } from "../../chat/drawing/scene/stage";

/** What jsdom leaves out and a scene asks for. */
export function fakeBrowser(): { see: (isSeen: boolean) => void; resize: () => void; scale: EventTarget } {
  let report: IntersectionObserverCallback = () => {};
  let resize = () => {};
  class FakeVisibility {
    constructor(callback: IntersectionObserverCallback) {
      report = callback;
    }
    observe() {}
    disconnect() {}
  }
  class FakeSize {
    constructor(callback: () => void) {
      resize = callback;
    }
    observe() {}
    disconnect() {}
  }
  const scale = new EventTarget();
  Object.assign(window, { IntersectionObserver: FakeVisibility, ResizeObserver: FakeSize, matchMedia: () => scale });
  Object.assign(window, { CSS: { supports: (property: string, value: string) => isKnown(property, value) } });
  return { scale, resize: () => resize(), see: (isIntersecting) => report([{ isIntersecting }] as IntersectionObserverEntry[], {} as IntersectionObserver) };
}
const isKnown = (property: string, value: string) =>
  property === "color" ? /^(#[0-9a-f]{3,8}|red|green|lightgreen|blue|black|white|(rgba?|var)\(.*\))$/i.test(value) : value.trim() !== "";

export const parseScene = (inside: string, attributes = "") => {
  document.body.innerHTML = `<a-scene ${attributes}>${inside}</a-scene>`;
  return document.querySelector("a-scene") as HTMLElement;
};

export interface TestScene {
  stage: Stage;
  shapes: Shape[];
  read(inside: string, isWriting?: boolean): Shape[];
}

/** Reads a scene and puts everything in its place, without a picture. */
export function testScene(inside: string, known: string[] = []): TestScene {
  fakeBrowser();
  // Without a page there are no colours. The palette has tests of its own.
  const palette: Palette = { toneOf: () => [0, 0.5, 0.7], opacityOf: () => 1, mainColorOf: () => null, forget: vi.fn() };
  const stage = createStage({ view: window, palette, isStill: false, wake: vi.fn() });
  const reader = createReader(stage);
  reader.keep(known);
  const read = (text: string, isWriting = false) => {
    reader.read(parseScene(text), isWriting);
    measureRoom(stage);
    return [...stage.shapes.values()];
  };
  return { stage, shapes: read(inside), read };
}

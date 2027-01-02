import { vi } from "vitest";

/** jsdom moves nothing and measures nothing. These stand in, and write down what was asked to move. */
export interface Movement {
  element: Element;
  frames: Keyframe[];
  delay: number;
  isDone: boolean;
}

/** jsdom has no DOMRect either. */
class FakeRect {
  readonly left: number;
  readonly top: number;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  constructor(x = 0, y = 0, width = 0, height = 0) {
    this.x = this.left = x;
    this.y = this.top = y;
    this.width = width;
    this.height = height;
  }
}

/** Every element of a drawing has the box its attributes give it. */
function boxFromAttributes(this: Element): DOMRect {
  const number = (name: string) => Number(this.getAttribute(name) ?? 0);
  return new DOMRect(number("x"), number("y"), number("width"), number("height"));
}

export function fakeMotion(): Movement[] {
  const movements: Movement[] = [];
  vi.stubGlobal("DOMRect", FakeRect);
  Element.prototype.animate = function (frames, options) {
    const movement: Movement = { element: this, frames: frames as Keyframe[], delay: (options as KeyframeAnimationOptions).delay ?? 0, isDone: false };
    movements.push(movement);
    let resolve = () => {};
    const finished = new Promise<void>((done) => (resolve = done));
    const animation = {
      onfinish: null as (() => void) | null,
      finished,
      finish() {
        movement.isDone = true;
        animation.onfinish?.();
        resolve();
      },
    };
    return animation as unknown as Animation;
  };
  Object.assign(SVGElement.prototype, { getBBox: boxFromAttributes, getTotalLength: () => 100 });
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(boxFromAttributes);
  return movements;
}

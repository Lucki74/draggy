// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { recordCanvases } from "../chat/drawing/canvasReplay";
import { createMoves } from "../chat/drawing/moves";
import { fakeMotion } from "./helpers/fakeMotion";

/** jsdom has no canvas to draw on. This one writes down what it is told. */
class FakeContext {
  readonly log: string[] = [];
  #fillStyle = "";
  readonly canvas: HTMLCanvasElement;
  constructor(canvas: HTMLCanvasElement) {
    this.canvas = canvas;
  }
  get fillStyle() {
    return this.#fillStyle;
  }
  set fillStyle(value: string) {
    this.#fillStyle = value;
    this.log.push(`color ${value}`);
  }
  fillRect(...place: number[]) {
    this.log.push(`fill ${place}`);
  }
  drawImage(picture: unknown) {
    if (!picture) throw new TypeError("no picture");
  }
  measureText(text: string) {
    return { width: text.length };
  }
}

const contexts = new Map<HTMLCanvasElement, FakeContext>();
const original = Object.getOwnPropertyDescriptors(FakeContext.prototype);
const contextOf = (canvas: HTMLCanvasElement) => {
  if (!contexts.has(canvas)) contexts.set(canvas, new FakeContext(canvas));
  return contexts.get(canvas)!;
};
const addCanvas = () => {
  const canvas = document.createElement("canvas");
  document.body.append(canvas);
  return canvas;
};
let nextFrames: FrameRequestCallback[] = [];
const runFrame = () => {
  const frames = nextFrames;
  nextFrames = [];
  for (const frame of frames) frame(0);
};

beforeEach(() => {
  fakeMotion();
  contexts.clear();
  document.body.innerHTML = "";
  vi.stubGlobal("CanvasRenderingContext2D", FakeContext);
  vi.stubGlobal("requestAnimationFrame", (frame: FrameRequestCallback) => nextFrames.push(frame));
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (this: HTMLCanvasElement) {
    return contextOf(this) as never;
  });
});
afterEach(() => {
  Object.defineProperties(FakeContext.prototype, original);
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("a canvas that is drawn by a script", () => {
  it("draws a canvas that was set up twice as it is after the second time", () => {
    const canvas = addCanvas();
    const replay = recordCanvases();
    const setUp = () => {
      canvas.width = 200;
      const context = canvas.getContext("2d")!;
      context.fillStyle = "red";
      context.fillRect(0, 0, 5, 5);
    };
    setUp();
    setUp();
    const [drawing] = replay.stop();
    expect(drawing.calls).toHaveLength(2);
    expect(canvas.width).toBe(200);
    canvas.width = 100;
    expect(canvas.width).toBe(100);
  });

  it("is not the picture of a 3D scene", () => {
    const replay = recordCanvases();
    const scene = document.createElement("a-scene");
    const canvas = addCanvas();
    scene.append(canvas);
    document.body.append(scene);
    contextOf(canvas).fillRect(0, 0, 9, 9);
    expect(replay.stop()).toEqual([]);
  });

  it("draws itself again in the same order, spread over the time", () => {
    let now = 0;
    vi.spyOn(performance, "now").mockImplementation(() => now);
    const replay = recordCanvases(1000);
    const context = contextOf(addCanvas());
    context.fillStyle = "red";
    for (let x = 1; x <= 10; x += 1) context.fillRect(x, 1, 1, 1);
    expect(context.measureText("four").width).toBe(4);
    const drawings = replay.stop();
    replay.play(drawings, document.body, createMoves(window).play);

    const cover = contextOf(drawings[0].cover);
    now = 300;
    runFrame();
    const halfway = cover.log.length;
    expect(halfway).toBeGreaterThan(1);
    expect(halfway).toBeLessThan(context.log.length);
    now = 1000;
    runFrame();
    expect(cover.log).toEqual(context.log);
  });

  it("leaves the page its own canvas once it has stopped", () => {
    const replay = recordCanvases();
    expect(Object.getOwnPropertyDescriptor(FakeContext.prototype, "fillRect")).not.toEqual(original.fillRect);
    replay.stop();
    expect(Object.getOwnPropertyDescriptors(FakeContext.prototype)).toEqual(original);
  });

  it("starts a moving page at its last whole picture, with the settings from before", () => {
    const replay = recordCanvases(0);
    const canvas = addCanvas();
    const context = contextOf(canvas);
    context.fillStyle = "blue";
    for (const step of [1, 2]) {
      context.fillRect(0, 0, canvas.width, canvas.height);
      context.fillRect(step, 5, 1, 1);
      context.fillRect(step, 6, 1, 1);
    }
    const drawings = replay.stop();
    replay.play(drawings, document.body, createMoves(window).play);
    expect(contextOf(drawings[0].cover).log).toEqual(["color blue", `fill 0,0,${canvas.width},${canvas.height}`, "fill 2,5,1,1", "fill 2,6,1,1"]);
  });

  it("passes over a call that failed in the page too", () => {
    const replay = recordCanvases(0);
    const context = contextOf(addCanvas());
    expect(() => context.drawImage(null)).toThrow();
    context.fillRect(1, 2, 3, 4);
    const drawings = replay.stop();
    replay.play(drawings, document.body, createMoves(window).play);
    expect(contextOf(drawings[0].cover).log).toEqual(["fill 1,2,3,4"]);
  });

  it("draws a canvas again that was filled before it came into the page", () => {
    const replay = recordCanvases();
    const canvas = document.createElement("canvas");
    contextOf(canvas).fillRect(0, 0, 1, 1);
    document.body.append(canvas);
    expect(replay.stop().map((drawing) => drawing.canvas)).toEqual([canvas]);
  });

  it("keeps no canvas that is not in the page or was only asked for its context", () => {
    const replay = recordCanvases();
    contextOf(document.createElement("canvas")).fillRect(0, 0, 1, 1);
    contextOf(addCanvas()).fillStyle = "red";
    expect(replay.stop()).toEqual([]);
  });
});

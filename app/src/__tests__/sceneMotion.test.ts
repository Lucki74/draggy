// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { colorOf } from "../chat/drawing/scene/appearance";
import { createCamera } from "../chat/drawing/scene/camera";
import { animated, followControls } from "../chat/drawing/scene/motion";
import { mapVector, positionOf, type Vector } from "../chat/drawing/scene/numbers";
import { placeShapes, standOnGround } from "../chat/drawing/scene/placing";
import { createShow } from "../chat/drawing/scene/show";
import { testScene } from "./helpers/fakeScene";

const rounded = (vector: Vector) => mapVector(vector, (value) => Math.round(value * 100) / 100 + 0);

describe("an animation", () => {
  const placeAt = (animation: string, time: number) => {
    const { motions, position } = testScene(`<a-box position="1 2 3" animation="${animation}"></a-box>`).shapes[0];
    return rounded(animated(motions, "position", position, time));
  };

  it.each([
    ["property: position; to: 11 2 3; dur: 1000; easing: linear", 250, [3.5, 2, 3]],
    ["property: position; to: 11 2 3; dur: 1000; easing: linear", 5000, [11, 2, 3]],
    ["property: position; to: 11 2 3; dur: 1000; easing: linear; loop: true", 1250, [3.5, 2, 3]],
    ["property: position; to: 11 2 3; dur: 1000; easing: linear; loop: true; dir: alternate", 1250, [8.5, 2, 3]],
    ["property: position.y; to: 6; dur: 1000; easing: linear", 500, [1, 4, 3]],
    ["property: position; to: 11 2 3; dur: 1000; easing: linear; loop: 1; dir: alternate", 999, [10.99, 2, 3]],
    ["property: position; to: 11 2 3; dur: 1000; easing: linear; loop: 1; dir: alternate", 1000, [11, 2, 3]],
    ["property: position; to: 11 2 3; dur: 1000; easing: linear; loop: 2; dir: alternate", 1999, [1.01, 2, 3]],
    ["property: position; to: 11 2 3; dur: 1000; easing: linear; loop: 2; dir: alternate", 2000, [1, 2, 3]],
    ["property: position; to: 11 2 3; dur: 1000; easing: linear; loop: 3; dir: alternate", 9000, [11, 2, 3]],
    // With reduced motion what ends is at its end, and what never ends stays as it was written.
    ["property: position; from: 5 5 5; to: 11 2 3", Infinity, [11, 2, 3]],
    ["property: position; from: 5 5 5; to: 11 2 3; loop: true", Infinity, [1, 2, 3]],
  ])("%s after %s ms", (animation, time, place) => {
    expect(placeAt(animation, time)).toEqual(place);
  });
});

describe("a colour", () => {
  it("goes from one to another in its time, and is the last one when nothing may move", () => {
    const { stage, shapes } = testScene(`<a-box color="rgb(9, 1, 1)" animation="property: material.color; from: rgb(0, 1, 1); to: rgb(100, 1, 1); dur: 1000; easing: linear"></a-box>`);
    stage.palette.toneOf = (text) => [Number(text.match(/\d+/)?.[0]), 0, 0];
    const redAt = (time: number) => {
      stage.motionClock = time;
      return colorOf(shapes[0], stage)[0];
    };
    expect([0, 250, 2000, Infinity].map(redAt)).toEqual([0, 25, 100, 100]);
  });
});

describe("a slider", () => {
  const addSlider = (value: string) => {
    document.getElementById("open")?.remove();
    const slider = Object.assign(document.createElement("input"), { id: "open", type: "range", value });
    document.body.append(slider);
  };

  it("moves what hangs on it, also when a script has put another one in its place", () => {
    const { stage, shapes } = testScene(`<a-box animation="property: position; to: 10 0 0; slider: #open"></a-box>`);
    const follow = () => {
      for (let i = 0; i < 40; i += 1) followControls(stage, 0.5);
      placeShapes(stage);
      return positionOf(shapes[0].matrix)[0];
    };
    addSlider("50");
    expect(follow()).toBeCloseTo(5);
    addSlider("100");
    expect(follow()).toBeCloseTo(10);
  });

  it("mixes a colour", () => {
    const { stage, shapes } = testScene(`<a-box color="rgb(0, 1, 1)" animation="property: color; to: rgb(100, 1, 1); slider: #open"></a-box>`);
    stage.palette.toneOf = (text) => [Number(text.match(/\d+/)?.[0]), 0, 0];
    addSlider("25");
    followControls(stage, 1);
    expect(colorOf(shapes[0], stage)[0]).toBeCloseTo(25);
  });
});

describe("what a shape stands on or is tied to", () => {
  const land = `<a-surface id="land" width="8" depth="8" height="4">0 4 0\n0 4 0\n0 4 0\n</a-surface>`;
  it("follows the ground on its way", () => {
    const { stage, shapes } = testScene(`${land}<a-box on="#land" position="-4 0 0" animation="property: position; to: 4 0 0; dur: 1000; easing: linear"></a-box>`);
    const heights = [0, 250, 500, 1000].map((time) => {
      stage.motionClock = time;
      standOnGround(stage, time);
      placeShapes(stage);
      return positionOf(shapes[1].matrix)[1];
    });
    expect(heights.map(Math.round)).toEqual([0, 2, 4, 0]);
  });

  it("stands in a group that grows from nothing, and in one that lies on its side", () => {
    for (const group of [`animation="property: scale; from: 0 0 0; to: 1 1 1"`, `rotation="90 0 0"`]) {
      const { shapes, stage } = testScene(`${land}<a-entity ${group}><a-box on="#land"></a-box></a-entity>`);
      expect(shapes.every(({ fullMatrix }) => fullMatrix.every(Number.isFinite))).toBe(true);
      expect(stage.room.slices.flat().every(Number.isFinite)).toBe(true);
    }
  });

  it("is another one for every copy", () => {
    const { shapes } = testScene(`<a-sphere class="ball" position="2 0 0"></a-sphere><a-sphere class="ball" position="6 0 0"></a-sphere><a-line repeat="2" start="0 0 0" end=".ball"></a-line>`);
    expect(shapes.slice(2).map((shape) => rounded(positionOf(shape.matrix))[0])).toEqual([1, 3]);
  });

  it("may be a plain place", () => {
    const [tube] = testScene(`<a-tube start="0 0 0" end="4 0 0"></a-tube>`).shapes;
    expect(tube.isTied).toBe(true);
    expect(positionOf(tube.matrix)[0]).toBeCloseTo(2);
  });

  it("leaves it where it is when there is no such ground", () => {
    expect(rounded(positionOf(testScene(`<a-box on="#none" position="1 2 3"></a-box>`).shapes[0].matrix))).toEqual([1, 2, 3]);
  });
});

describe("a surface", () => {
  const risenAfter = (isGoingOn: boolean) => {
    const { stage, shapes } = testScene("<a-surface>1 2\n3 4\n5 6</a-surface>");
    const show = createShow(stage, createCamera(false), true);
    if (isGoingOn) show.goOnFrom(0, 0);
    show.step(0.016);
    return shapes[0].risen;
  };

  it("rises row by row, but not again when another copy of the scene stood here", () => {
    expect(risenAfter(false)).toBeLessThan(1);
    expect(risenAfter(true)).toBeGreaterThan(3);
  });
});

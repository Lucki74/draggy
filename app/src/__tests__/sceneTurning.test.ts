// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { measureRoom } from "../chat/drawing/scene/rooms";
import { testScene } from "./helpers/fakeScene";

/** The room a scene takes at 40 moments, half a second apart in its animations. */
function roomsWhileAnimated(inside: string) {
  const { stage } = testScene(inside);
  return Array.from({ length: 40 }, (_, index) => {
    stage.motionClock = index * 500;
    measureRoom(stage);
    return stage.room;
  });
}

/** The same while a script turns something with every picture, by the angles it is given. */
function roomsWhileTurned(inside: (angle: number) => string, angles: number[]) {
  const scene = testScene(inside(0));
  return angles.map((angle) => {
    scene.stage.clock += 16;
    scene.read(inside(angle));
    return scene.stage.room;
  });
}

const sizesOf = (rooms: { size: string }[]) => new Set(rooms.map(({ size }) => size)).size;
const range = (rooms: { radius: number }[]) => Math.max(...rooms.map(({ radius }) => radius)) / Math.min(...rooms.map(({ radius }) => radius));
const TURN = "property: rotation; to: 0 0 360; dur: 20000; easing: linear; loop: true";
const steps = (count: number, step: number) => Array.from({ length: count }, (_, index) => index * step);

describe("the room of what moves", () => {
  const boundsOf = (inside: string) => testScene(inside).stage.room.size.split(",").map(Number);
  const near = (numbers: number[]) => numbers.map((value) => expect.closeTo(value, 1));

  it.each([
    ["grows from nothing", `<a-box width="6" height="6" depth="6" animation="property: scale; from: 0 0 0; to: 1 1 1"></a-box>`, [-3, -3, -3, 3, 3, 3]],
    ["goes far", `<a-box animation="property: position; from: 0 0 0; to: 12 0 0"></a-box>`, [-0.5, -0.5, -0.5, 12.5, 0.5, 0.5]],
    ["goes to and fro without end", `<a-box animation="property: position; to: 0 9 0; dir: alternate; loop: true"></a-box>`, [-0.5, -0.5, -0.5, 0.5, 9.5, 0.5]],
    ["stands in something that goes far", `<a-entity animation="property: position.x; to: 8"><a-box></a-box></a-entity>`, [-0.5, -0.5, -0.5, 8.5, 0.5, 0.5]],
  ])("holds the whole way of what %s, at every moment", (_, inside, bounds) => {
    expect(boundsOf(inside)).toEqual(near(bounds));
    expect(sizesOf(roomsWhileAnimated(inside))).toBe(1);
  });

  it("is that of the place a script moves something to, before it has glided there", () => {
    const scene = testScene(`<a-box></a-box><a-box id="lift"></a-box>`);
    scene.stage.clock += 1000;
    scene.read(`<a-box></a-box><a-box id="lift" position="0 5 0"></a-box>`);
    expect(Number(scene.stage.room.size.split(",")[4])).toBeCloseTo(5.5);
  });
});

describe("the room of a ground", () => {
  it.each(["", `label="Ground"`])("does not count under towers: %s", (name) => {
    const { stage } = testScene(`<a-plane rotation="-90 0 0" width="40" height="20" ${name}></a-plane><a-box height="3" position="0 1.5 0"></a-box><a-box position="2 0.5 0"></a-box>`);
    expect(stage.room.radius).toBeLessThan(3);
  });
});

describe("the room of what turns", () => {
  it.each([
    ["blades on a mill", `<a-entity position="0 3 0" animation="${TURN}"><a-box position="0 1.5 0" width=".4" height="3" depth=".1"></a-box></a-entity>`],
    ["a box round its own middle", `<a-box width="3" height="1" position="0 2 0" animation="${TURN}"></a-box>`],
    ["round an axis that leans", `<a-entity rotation="0 40 30"><a-box position="2 0 0" animation="${TURN}"></a-box></a-entity>`],
    ["round X, of one angle only", `<a-box height="4" animation="property: rotation.x; from: 0; to: 180; dur: 9000"></a-box>`],
    ["a wheel in a turning group", `<a-entity animation="${TURN}"><a-torus position="2 0 0" radius="1" animation="${TURN}"></a-torus></a-entity>`],
  ])("is the same at every moment: %s", (_, inside) => {
    expect(sizesOf(roomsWhileAnimated(inside))).toBe(1);
  });

  it("holds everything at every moment", () => {
    const blade = `<a-box position="0 1.5 0" width=".4" height="3" depth=".1"></a-box>`;
    const [{ size }] = roomsWhileAnimated(`<a-entity position="0 3 0" animation="${TURN}">${blade}</a-entity>`);
    const [left, low, , right, high] = size.split(",").map(Number);
    // The far corners of the blade are 3 up and 0.2 aside.
    const reach = Math.hypot(3, 0.2);
    expect([left, low, right, high].map((value) => Math.abs(value))).toEqual([reach, reach - 3, reach, reach + 3].map((value) => expect.closeTo(value, 2)));
  });

  it("does not change while a script turns wheels, from the first moment on", () => {
    const wheels = (angle: number) => `<a-entity position="0 4 0" rotation="0 0 ${angle}"><a-torus radius="3"></a-torus><a-gear radius="2" teeth="20"></a-gear></a-entity>`;
    expect(range(roomsWhileTurned(wheels, steps(200, 1.7)))).toBeLessThan(1.001);
  });

  it("stays as it is once a script has turned something with corners far enough", () => {
    const bar = (angle: number) => `<a-box width="4" height=".5" position="0 3 0" rotation="0 0 ${angle}"></a-box>`;
    expect(sizesOf(roomsWhileTurned(bar, steps(200, 2)).slice(50))).toBe(1);
  });

  it("is not a whole circle for what only swings", () => {
    const pendulum = (angle: number) => `<a-entity position="0 5 0" rotation="0 0 ${angle}"><a-sphere position="0 -4 0" radius=".5"></a-sphere></a-entity>`;
    const rooms = roomsWhileTurned(pendulum, steps(200, 0.1).map((time) => 25 * Math.sin(time)));
    expect(Math.max(...rooms.map(({ radius }) => radius))).toBeLessThan(1.5);
  });
});

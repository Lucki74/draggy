// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import { colorOf, fillOf, linesOf, solidityOf, uncoveredAlong, veilWalls } from "../chat/drawing/scene/appearance";
import { aim, createCamera } from "../chat/drawing/scene/camera";
import { LIMITS } from "../chat/drawing/scene/limits";
import { buildMesh, detailFor, LEAST_DETAIL, triangleCount } from "../chat/drawing/scene/meshes";
import { depthOf, positionOf, transform, type Vector } from "../chat/drawing/scene/numbers";
import { placeShapes } from "../chat/drawing/scene/placing";
import { bodiesOf, createPointing, isBetween } from "../chat/drawing/scene/pointing";
import { createReader } from "../chat/drawing/scene/reading";
import { measureRoom } from "../chat/drawing/scene/rooms";
import { halfSizeOf, middleOf, type Shape } from "../chat/drawing/scene/shape";
import type { Stage } from "../chat/drawing/scene/stage";
import { parseScene, testScene } from "./helpers/fakeScene";

const rounded = (vector: Vector) => vector.map((value) => Math.round(value * 100) / 100 + 0);
const placesOf = (shapes: Shape[]) => shapes.map((shape) => rounded(positionOf(shape.matrix)));
const meshSourcesOf = (shapes: Shape[]) => shapes.flatMap(({ mesh, measures, land }) => (mesh ? [{ mesh, measures, land }] : []));
const labelled = (shapes: Shape[], label: string) => shapes.find((shape) => shape.label === label) as Shape;

describe("a finished page whose script changes its scene", () => {
  const page = (inside: string) => {
    const { stage } = testScene("");
    const reader = createReader(stage);
    const scene = parseScene(inside);
    const read = () => {
      reader.read(scene, false);
      measureRoom(stage);
      return [...stage.shapes.values()];
    };
    return { stage, scene, read };
  };
  const placeOf = (shapes: Shape[], name: string) => rounded(positionOf(shapes.find(({ element }) => element.id === name)?.fullMatrix as Shape["fullMatrix"]));

  it("moves nothing when one of the shapes goes", () => {
    const { stage, scene, read } = page(`<a-box id="a"></a-box><a-box id="b" position="5 0 0"></a-box><a-box id="c" position="10 0 0"></a-box>`);
    read();
    stage.clock += 1000;
    scene.firstElementChild?.remove();
    const shapes = read();
    expect(shapes).toHaveLength(2);
    expect([placeOf(shapes, "b"), placeOf(shapes, "c")]).toEqual([[5, 0, 0], [10, 0, 0]]);
    expect(shapes.every(({ changedAt }) => changedAt === undefined)).toBe(true);
  });

  it("lets a new shape arrive beside those that are there, in the order of the page", () => {
    const { stage, scene, read } = page(`<a-box id="a"></a-box><a-box id="b" position="5 0 0"></a-box>`);
    read();
    stage.clock += 1000;
    scene.firstElementChild?.remove();
    scene.insertAdjacentHTML("beforeend", `<a-entity id="c" position="0 3 0"><a-box id="d"></a-box></a-entity>`);
    scene.insertAdjacentHTML("afterbegin", `<a-box id="e" position="-5 0 0"></a-box>`);
    const shapes = read();
    expect(shapes.map(({ element }) => element.id)).toEqual(["e", "b", "c", "d"]);
    expect(placeOf(shapes, "b")).toEqual([5, 0, 0]);
    expect(placeOf(shapes, "d")).toEqual([0, 3, 0]);
  });

  it("only glides when the same shapes are written anew", () => {
    const { stage, scene, read } = page(`<a-box label="A"></a-box><a-sphere></a-sphere>`);
    const [box] = read();
    stage.clock += 1000;
    scene.innerHTML = `<a-box label="A" position="3 0 0"></a-box><a-sphere></a-sphere>`;
    expect(read()[0]).toBe(box);
    expect(box.changedAt).toBe(stage.clock);
  });
});

describe("another shape in the place of one", () => {
  it.each([
    ["a tube", `<a-tube path="0 0 0, 0 5 0, 4 5 0"></a-tube>`],
    ["a spring", `<a-spring start="0 0 0" end="0 9 0"></a-spring>`],
    ["a surface", `<a-surface>1 2\n3 4\n</a-surface>`],
    ["bars", `<a-bars rows="a,b">1 2\n3 4\n</a-bars>`],
    ["a plane that lies", "<a-plane></a-plane>"],
    ["a box on a surface", `<a-box on="#land"></a-box>`],
    ["a light", "<a-light></a-light>"],
  ])("keeps nothing of %s", (_, before) => {
    const plain = `<a-box position="0 0.5 0"></a-box>`;
    const [fresh] = testScene(plain).shapes;
    for (const isWriting of [true, false]) {
      const { stage, read } = testScene("");
      read(before, isWriting);
      stage.clock += 1000;
      const [box] = read(plain, isWriting);
      stage.clock += 1000;
      const [later] = read(plain, isWriting);
      expect(later).toBe(box);
      expect(rounded(positionOf(box.fullMatrix))).toEqual([0, 0.5, 0]);
      for (const name of ["shift", "halfSize", "spring", "ends", "standsOn", "field", "ramp", "light", "mayLie", "land", "axis", "lift", "rotation"] as const) expect(box[name], name).toEqual(fresh[name]);
    }
  });
});

describe("reading a scene", () => {
  it.each([
    ["very many elements", "<a-box></a-box>".repeat(2000)],
    ["repeats in repeats", `<a-entity repeat="300"><a-entity repeat="300"><a-box repeat="300"></a-box></a-entity></a-entity>`],
    ["a repeat without end", `<a-box repeat="1e999"></a-box>`],
  ])("stops at the number of shapes: %s", (_, inside) => {
    expect(testScene(inside).shapes.length).toBeLessThanOrEqual(LIMITS.shapes);
  });


  it("cuts round shapes coarser before a picture takes too long", () => {
    const { stage, shapes } = testScene(`<a-sphere repeat="300"></a-sphere><a-torus repeat="300"></a-torus>`);
    const total = meshSourcesOf(shapes).reduce((sum, source) => sum + triangleCount(source, stage.detail), 0);
    expect(total).toBeLessThanOrEqual(LIMITS.triangles);
    expect(detailFor(meshSourcesOf(testScene("<a-sphere></a-sphere>").shapes))).toBe(1);
  });

  it.each([
    "<a-box></a-box>",
    "<a-plane></a-plane>",
    "<a-sphere></a-sphere>",
    `<a-sphere theta-length="90"></a-sphere>`,
    "<a-cylinder></a-cylinder>",
    `<a-cylinder open-ended="true"></a-cylinder>`,
    "<a-torus></a-torus>",
    "<a-ring></a-ring>",
    "<a-gear></a-gear>",
    `<a-gear hole="0.3"></a-gear>`,
    `<a-spring turns="40"></a-spring>`,
    `<a-tube path="0 0 0, 1 1 0, 2 0 0"></a-tube>`,
    "<a-surface>1 2 3\n3 4 5\n</a-surface>",
    `<a-surface base="1">1 2 3\n3 4 5\n</a-surface>`,
    `<a-surface>${`${"1 2 ".repeat(20)}\n`.repeat(40)}</a-surface>`,
  ])("knows how many triangles there are in %s", (inside) => {
    const [source] = meshSourcesOf(testScene(inside).shapes);
    for (const detail of [1, 0.5, LEAST_DETAIL]) expect(triangleCount(source, detail)).toBe(buildMesh(source, detail).triangles.length / 3);
  });

  it("leaves shapes out when even the coarsest ones are too many triangles", () => {
    const { shapes } = testScene(`<a-entity repeat="2"><a-gear teeth="200" hole="0.5" rim="1.2" repeat="300"></a-gear></a-entity>`);
    const total = meshSourcesOf(shapes).reduce((sum, source) => sum + triangleCount(source, LEAST_DETAIL), 0);
    expect(total).toBeGreaterThan(LIMITS.triangles * 0.9);
    expect(total).toBeLessThan(LIMITS.triangles * 1.02);
  });

  it("comes to an end with a repeat of something that is no shape", () => {
    const nested = `<div repeat="1e99">`.repeat(5) + "</div>".repeat(5);
    expect(testScene(`${nested}<a-camera repeat="1e99"></a-camera><a-box></a-box>`).shapes).toHaveLength(1);
  });

  it("looks only at the last element again while the text grows", () => {
    const { read } = testScene("");
    const boxes = "<a-box></a-box>".repeat(100);
    read(boxes, true);
    const asked = vi.spyOn(Element.prototype, "getAttribute");
    expect(read(`${boxes}<a-box></a-box>`, true)).toHaveLength(101);
    expect(asked.mock.calls.length).toBeLessThan(200);
    asked.mockRestore();
  });

  it("holds on to the newest page only, while each reading comes in a page of its own", () => {
    const { stage } = testScene("");
    const reader = createReader(stage);
    const parts = [`<div><a-box id="a" repeat="2"></a-box></div>`, `<a-entity id="b"><a-sphere id="c"></a-sphere></a-entity>`, `<a-bars id="d">1 2\n3 4\n</a-bars>`, `<a-box id="e"></a-box>`];
    const page = (count: number) => new DOMParser().parseFromString(`<a-scene>${parts.slice(0, count).join("")}</a-scene>`, "text/html");
    let last = document;
    for (let count = 1; count <= parts.length; count += 1) {
      last = page(count);
      reader.read(last.querySelector("a-scene") as Element, true);
    }
    const elements = [...stage.shapes.values()].map(({ element }) => element);
    expect(elements.every(({ ownerDocument }) => ownerDocument === last)).toBe(true);
    expect(elements.map(({ id }) => id)).toEqual(["a", "a", "b", "c", "d", "d", "d", "d", "d", "e"]);
  });

  it("builds a surface again when only its base has changed", () => {
    const surface = (base: number) => `<a-surface base="${base}">1 2\n3 4\n</a-surface>`;
    const { shapes, read } = testScene(surface(1));
    const { measures } = shapes[0];
    expect(read(surface(3))[0].measures).not.toEqual(measures);
  });

  it("does not follow elements without end into the depth", () => {
    const { shapes } = testScene("<a-entity>".repeat(500) + "<a-box></a-box>");
    expect(shapes.length).toBeLessThanOrEqual(LIMITS.depth);
  });

  it("limits a surface and a field of bars", () => {
    const rows = `${"1 2 ".repeat(400)}\n`.repeat(400);
    const { shapes } = testScene(`<a-surface>${rows}</a-surface><a-bars>${rows}</a-bars>`);
    const cells = shapes[0].land?.rows.flat().length ?? 0;
    expect(cells).toBeGreaterThan(1000);
    expect(cells).toBeLessThanOrEqual(LIMITS.surfaceCells);
    expect(shapes.length).toBeLessThanOrEqual(LIMITS.shapes);
    expect(testScene(`<a-surface>${"1 2\n".repeat(400)}</a-surface>`).shapes[0].land?.rows).toHaveLength(LIMITS.rowsOrColumns);
  });

  it("evens out a surface with short rows and broken numbers", () => {
    const [land] = testScene("<a-surface>1 2 3\n4 .\n7 8 9 10</a-surface>").shapes;
    expect(land.land?.rows).toEqual([[1, 2, 3, 3], [4, 0, 0, 0], [7, 8, 9, 10]]);
  });

  it("waits for the end of a row while the text arrives", () => {
    const { read } = testScene("");
    expect(read("<a-surface>1 2\n3 4\n5", true)[0].rowCount).toBe(2);
    expect(read("<a-surface>1 2\n3 4\n5 6</a-surface>")[0].rowCount).toBe(3);
  });

  it("gives a surface the room of its whole from the start", () => {
    const { shapes, stage } = testScene(`<a-surface count="5" depth="8">1 2\n3 4</a-surface>`);
    expect(shapes[0].land?.depth).toBe(2);
    expect(stage.room.center[2]).toBeCloseTo(0);
  });

  it("keeps what follows a tag that was never closed", () => {
    expect(testScene(`<a-text value="A"><a-box></a-box>`).shapes[1].parent).toBeNull();
    expect(testScene(`<a-light><a-box></a-box>`).shapes[1].parent).toBeNull();
    expect(testScene(`<a-sky color="red"><a-box></a-box>`).shapes).toHaveLength(1);
    expect(testScene(`<p><b><a-box></a-box></b></p>`).shapes).toHaveLength(1);
  });

  it("leaves out forms and its own elements", () => {
    expect(testScene(`<form><a-box></a-box></form><div data-scene=""><a-box></a-box></div>`).shapes).toHaveLength(0);
  });

  it("keeps a shape through every reading and lets one go that is gone", () => {
    const { read } = testScene("");
    const [first] = read(`<a-box color="red"></a-box><a-`, true);
    const [again, second] = read(`<a-box color="red"></a-box><a-sphere></a-sphere>`);
    expect(again).toBe(first);
    expect(second.kind).toBe("sphere");
    expect(read(`<a-box color="red"></a-box>`)).toEqual([first]);
  });

  it("lets shapes arrive one after another, but not what already stood", () => {
    const { shapes } = testScene("<a-box></a-box>".repeat(3), ["/0"]);
    expect(shapes[0].bornAt).toBeLessThan(0);
    expect(shapes[2].bornAt).toBeGreaterThan(shapes[1].bornAt);
    expect(shapes[2].bornAt).toBeLessThan(500);
  });

  it("lets many shapes that come at once arrive within half a second", () => {
    const born = testScene("<a-box></a-box>".repeat(200)).shapes.map((shape) => shape.bornAt);
    expect(born[199] - born[0]).toBeGreaterThan(300);
    expect(born[199] - born[0]).toBeLessThan(500);
  });

  it("changes a field when only an attribute of it changes", () => {
    const { read } = testScene(`<a-surface height="1">1 2\n3 4</a-surface>`);
    expect(read(`<a-surface height="3">1 2\n3 4</a-surface>`)[0].land?.height).toBe(3);
  });
});

describe("copies", () => {
  it("stand one step further each", () => {
    expect(placesOf(testScene(`<a-box repeat="3" position="1 0 0" step="2 0 0"></a-box>`).shapes)).toEqual([[1, 0, 0], [3, 0, 0], [5, 0, 0]]);
  });

  it("turn round the middle of their group, and round themselves without one", () => {
    const wheel = testScene(`<a-entity position="0 5 0"><a-box repeat="4" position="2 0 0" turn="0 0 90"></a-box></a-entity>`);
    expect(placesOf(wheel.shapes.slice(1))).toEqual([[2, 5, 0], [0, 7, 0], [-2, 5, 0], [0, 3, 0]]);
    expect(placesOf(testScene(`<a-box repeat="2" position="2 0 0" turn="0 0 90"></a-box>`).shapes)).toEqual([[2, 0, 0], [2, 0, 0]]);
  });
});

describe("where a shape stands", () => {
  const land = `<a-surface id="land" width="4" depth="4" height="2" min="0" max="2">2 2 2\n2 2 2\n2 2 2</a-surface>`;

  it("stands on the surface below it, and where its position says beside it", () => {
    const { shapes } = testScene(`${land}<a-box on="#land" position="1 0 1" label="on"></a-box><a-box on="#land" position="9 -1 0" label="off"></a-box>`);
    expect(positionOf(labelled(shapes, "on").matrix)[1]).toBeCloseTo(2);
    expect(positionOf(labelled(shapes, "off").matrix)[1]).toBeCloseTo(-1);
  });

  it("ties a line to two shapes and follows them", () => {
    const { read, shapes, stage } = testScene(`<a-sphere id="a"></a-sphere><a-line start="#a" end="#b"></a-line><a-sphere id="b" position="4 0 0"></a-sphere>`);
    expect(positionOf(shapes[1].matrix)[0]).toBeCloseTo(2);
    read(`<a-sphere id="a"></a-sphere><a-line start="#a" end="#b"></a-line><a-sphere id="b" position="8 0 0"></a-sphere>`);
    stage.clock += 1000;
    placeShapes(stage);
    expect(positionOf(shapes[1].matrix)[0]).toBeCloseTo(4);
    expect(shapes[1].size[1]).toBeCloseTo(8);
  });

  it("draws no line to a shape that is not there", () => {
    expect(testScene(`<a-line start="#a" end="#b"></a-line>`).shapes[0].isTied).toBe(false);
  });

  it("goes on from where it is when it is changed on its way", () => {
    const { read, shapes, stage } = testScene(`<a-box position="0 0 0"></a-box>`);
    const xAfter = (milliseconds: number) => {
      stage.clock += milliseconds;
      placeShapes(stage);
      return positionOf(shapes[0].matrix)[0];
    };
    read(`<a-box position="10 0 0"></a-box>`);
    const half = xAfter(200);
    expect(half).toBeGreaterThan(3);
    read(`<a-box position="20 0 0"></a-box>`);
    expect(xAfter(0)).toBeCloseTo(half);
    expect(xAfter(1000)).toBeCloseTo(20);
  });

  it("works out nothing again that rests", () => {
    const { shapes, stage } = testScene(`<a-entity><a-box></a-box></a-entity><a-box animation="to: 0 360 0; loop: true"></a-box>`);
    placeShapes(stage);
    stage.areShadowsOld = false;
    placeShapes(stage);
    expect(shapes.map((shape) => shape.hasMoved)).toEqual([false, false, true]);
    expect(stage.areShadowsOld).toBe(true);
  });

  it("hides what stands in a hidden group", () => {
    expect(testScene(`<a-entity visible="false"><a-box></a-box></a-entity>`).shapes.map((shape) => shape.isGone)).toEqual([true, true]);
  });

  it("lays a plane down that stands at the height of the floor", () => {
    const pitchOf = (markup: string) => testScene(markup).shapes[0].rotation[0];
    const house = `<a-box position="0 1 0" height="2"></a-box>`;
    expect(pitchOf(`<a-plane width="9" height="9"></a-plane>${house}`)).toBeCloseTo(-Math.PI / 2);
    expect(pitchOf(`<a-plane width="9" height="9" position="0 3 0"></a-plane>${house}`)).toBe(0);
    expect(pitchOf(`<a-plane width="9" height="9" y="3"></a-plane>${house}`)).toBe(0);
    expect(pitchOf(`<a-plane width="9" height="9" rotation="0 40 0"></a-plane>${house}`)).toBe(0);
  });
});

describe("the room a scene takes", () => {
  const cubes = `<a-box position="-1 .5 0"></a-box><a-box position="1 .5 0"></a-box>`;
  const radiusOf = (inside: string) => testScene(inside).stage.room.radius;

  it("is not that of a ground under everything", () => {
    const { stage, shapes } = testScene(`<a-box position="0 -.05 0" width="60" height=".1" depth="60"></a-box>${cubes}`);
    expect(shapes[0].isGround).toBe(true);
    expect(stage.room.radius).toBeLessThan(3);
  });

  it("counts a road beside things", () => {
    const { stage, shapes } = testScene(`<a-box position="4 .03 0" width="1" height=".06" depth="12"></a-box>${cubes}`);
    expect(shapes[0].isGround).toBe(false);
    expect(stage.room.radius).toBeGreaterThan(6);
  });

  it("is not that of one absurd or forgotten thing", () => {
    expect(radiusOf(`${cubes}<a-box position="1e6 0 0"></a-box>`)).toBeLessThan(3);
    expect(radiusOf(`${cubes}${cubes}${cubes}<a-box position="0 0 90" width=".1" height=".1" depth=".1"></a-box>`)).toBeLessThan(3);
  });

  it("keeps the room of something hidden, unless the rest would be tiny", () => {
    expect(radiusOf(`${cubes}<a-box position="3 .5 0" visible="false"></a-box>`)).toBeGreaterThan(radiusOf(cubes));
    expect(radiusOf(`${cubes}<a-box width="80" height="80" depth="80" visible="false"></a-box>`)).toBeLessThan(3);
  });

  it("reaches from the bottom of a surface to its top", () => {
    const { shapes, stage } = testScene(`<a-surface height="2" base="3" position="0 5 0">0 0\n0 9\n</a-surface>`);
    const { vertices } = buildMesh(meshSourcesOf(shapes)[0], 1);
    const heights = vertices.filter((_, index) => index % 8 === 1);
    expect([halfSizeOf(shapes[0])[1], middleOf(shapes[0])[1]]).toEqual([2.5, -0.5]);
    expect([Math.min(...heights), Math.max(...heights)]).toEqual([-3, 2]);
    expect(stage.room.floor).toBeLessThan(2);
  });

  it("shows every shape whole from every side", () => {
    const { stage } = testScene(`<a-box width="9" height=".3"></a-box><a-cylinder height="6" position="3 3 1"></a-cylinder><a-sphere position="-4 2 3"></a-sphere>`);
    Object.assign(stage, { isStill: true, width: 700, height: 420 });
    for (let yaw = -3; yaw < 3; yaw += 0.5) {
      for (const pitch of [-0.1, 0.4, 1.4]) {
        aim({ ...createCamera(true), radius: stage.room.radius, yaw, pitch }, stage, 1);
        for (const [x, y, z] of cornersOf(stage)) {
          const depth = depthOf(stage.projection, [x, y, z]);
          const [across, up] = transform(stage.projection, [x, y, z]);
          expect(Math.max(Math.abs(across / depth), Math.abs(up / depth))).toBeLessThan(1);
        }
      }
    }
  });
  /** The top and bottom of each shape, and its sides. */
  const cornersOf = (stage: Stage) =>
    [...stage.shapes.values()].flatMap((shape) =>
      [-0.5, 0.5].flatMap((x) => [-0.5, 0.5].flatMap((y) => [[x, y, 0], [0, y, x]].map((corner) => transform(shape.fullMatrix, corner)))),
    );

  it("finds the walls of a closed room and clears the one in the way", () => {
    const wall = (place: string, size: string) => `<a-box position="${place}" ${size}></a-box>`;
    const { stage, shapes } = testScene(
      wall("-4 1.5 0", `width=".1" height="3" depth="8"`) + wall("4 1.5 0", `width=".1" height="3" depth="8"`) + wall("0 1.5 -4", `width="8" height="3" depth=".1"`) + wall("0 1.5 4", `width="8" height="3" depth=".1"`) + `<a-box label="table"></a-box>`,
    );
    stage.eye = [0, 2, 20];
    veilWalls(stage, 1);
    for (let i = 0; i < 9; i += 1) veilWalls(stage, 1);
    expect(shapes.map((shape) => shape.isInWay)).toEqual([false, false, false, true, false]);
    expect(solidityOf(shapes[3], stage)).toBeLessThan(0.2);
  });
});

describe("how a shape arrives", () => {
  it.each([
    [`<a-box></a-box>`, 1],
    [`<a-box width="8" height=".06" depth="1"></a-box>`, 0],
    [`<a-box width="1" height=".06" depth="8"></a-box>`, 2],
    [`<a-box width="1" height="8" depth=".02" rotation="-90 0 0"></a-box>`, 1],
    [`<a-sphere scale="1 .02 1"></a-sphere>`, 0],
  ])("is uncovered along its height, or its longest side when it is low: %s", (markup, axis) => {
    expect(uncoveredAlong(testScene(markup).shapes[0])).toBe(axis);
  });

  it("draws its lines first, then its faces, and then stands", () => {
    const { bornAt } = testScene("<a-box></a-box>").shapes[0];
    const { shapes } = testScene("<a-box></a-box>");
    expect(linesOf(shapes[0], bornAt + 100)).toBeGreaterThan(0);
    expect(fillOf(shapes[0], bornAt + 100)).toBe(0);
    expect(fillOf(shapes[0], bornAt + 1100)).toBeGreaterThan(1);
  });

  it("lets a colour follow a slider at once and glide otherwise", () => {
    const { read, stage, shapes } = testScene(`<a-box color="rgb(1, 1, 1)"></a-box>`);
    // jsdom draws no colours.
    stage.palette.toneOf = (text) => [Number(text.match(/\d+/)?.[0]), 0, 0];
    colorOf(shapes[0], stage);
    stage.clock += 1000;
    read(`<a-box color="rgb(100, 1, 1)"></a-box>`);
    stage.clock += 50;
    expect(colorOf(shapes[0], stage)[0]).toBeLessThan(90);
    read(`<a-box color="rgb(200, 1, 1)"></a-box>`);
    expect(colorOf(shapes[0], stage)[0]).toBe(200);
  });
});

describe("what a pointer finds", () => {
  const hitIn = (inside: string) => {
    const { stage } = testScene(inside);
    Object.assign(stage, { isStill: true, width: 400, height: 400 });
    aim({ ...createCamera(true), radius: stage.room.radius, yaw: 0, pitch: 0 }, stage, 1);
    veilWalls(stage, 1);
    const [x, y] = transform(stage.projection, [0, 0, 0]);
    const depth = depthOf(stage.projection, [0, 0, 0]);
    return createPointing(stage).shapeAt(((x / depth) * 0.5 + 0.5) * 400, (0.5 - (y / depth) * 0.5) * 400);
  };

  it("is the nearest shape, and the place on it", () => {
    const hit = hitIn(`<a-box id="far" position="0 0 -3"></a-box><a-sphere id="near" radius=".5"></a-sphere>`);
    expect(hit?.shape.element.id).toBe("near");
    expect(hit?.place[2]).toBeCloseTo(0.5, 1);
  });

  it.each([
    ["the hole of a ring", `<a-torus radius="1" radius-tubular=".1"></a-torus>`],
    ["the missing part of a disc", `<a-cylinder rotation="90 0 0" position=".1 .1 0" theta-start="200" theta-length="90"></a-cylinder>`],
    ["something hidden", `<a-box visible="false"></a-box><a-box position="-2 0 0"></a-box><a-box position="2 0 0"></a-box>`],
  ])("is not %s", (_, inside) => {
    expect(hitIn(inside)).toBeNull();
  });

  it("is what stands in a room, and not the wall in the way", () => {
    const walls = [["-4 0 0", ".1 3 8"], ["4 0 0", ".1 3 8"], ["0 0 -4", "8 3 .1"], ["0 0 4", "8 3 .1"]].map(([place, size]) => `<a-box position="${place}" size="${size}"></a-box>`).join("");
    expect(hitIn(`${walls}<a-box id="table"></a-box>`)?.shape.element.id).toBe("table");
  });

  it("is what stands behind a glass", () => {
    expect(hitIn(`<a-box id="glass" opacity=".2" width="3" height="3" depth="3"></a-box><a-box id="inside"></a-box>`)?.shape.element.id).toBe("inside");
  });
});

describe("what stands in front of a name", () => {
  const isHidden = (body: string) => {
    const { stage } = testScene(body);
    stage.clock = 5000;
    return bodiesOf(stage).some((entry) => isBetween(entry, [0, 0, 9], [0, 0, -9]));
  };
  it.each([
    [`<a-box></a-box>`, true],
    [`<a-sphere></a-sphere>`, true],
    [`<a-cylinder></a-cylinder>`, true],
    [`<a-box position="4 0 0"></a-box>`, false],
    [`<a-box position="0 0 20"></a-box>`, false],
    [`<a-torus></a-torus>`, false],
    [`<a-cylinder open-ended="true"></a-cylinder>`, false],
    [`<a-box opacity=".2"></a-box>`, false],
    [`<a-box visible="false"></a-box>`, false],
  ])("%s hides it: %s", (body, hides) => {
    expect(isHidden(body)).toBe(hides);
  });
});

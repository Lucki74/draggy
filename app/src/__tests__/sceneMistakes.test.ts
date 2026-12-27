// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { positionOf, RADIANS } from "../chat/drawing/scene/numbers";
import { mendPage } from "../chat/drawing/mending";
import { readPage } from "../chat/drawing/unfinished";
import { buildFramePage } from "../chat/framePage";
import { drawHtml } from "../chat/htmlDrawing";
import { testScene } from "./helpers/fakeScene";

/** Ordinary mistakes of models. Every page here was once drawn wrong. */

const FLOOR = `<a-box position="0 -.05 0" scale="4 .1 3" color="#8a6a4d"></a-box>`;
const pageOf = (inside: string) => `<h2>Heading</h2>\n<a-scene title="A scene">\n${FLOOR}\n${inside}\n</a-scene>\n<p>A line below the scene.</p>`;
const readScene = (page: string, isWriting = false) => testScene(readPage(page, isWriting)!.page.querySelector("a-scene")?.innerHTML ?? "");
/** The shapes after the floor. */
const shapesIn = (inside: string) => readScene(pageOf(inside)).shapes.slice(1);
const placesIn = (inside: string) => shapesIn(inside).map(({ matrix }) => positionOf(matrix).map((value) => Math.round(value * 100) / 100 + 0));

describe("a tag of its own that closes itself", () => {
  it("holds nothing in the draft, in the still and in the finished page", () => {
    const page = "<my-dot/><p>After</p>";
    const inBody = (html: string) => new DOMParser().parseFromString(html, "text/html").querySelector("p")?.parentElement?.localName;
    expect(readPage(page, true)!.page.querySelector("p")?.parentElement?.localName).toBe("body");
    expect(inBody(drawHtml(page)?.page ?? "")).toBe("body");
    expect(inBody(buildFramePage(mendPage(page, false)).html)).toBe("body");
  });
});

describe("a scene that is never closed", () => {
  const page = `<a-scene>${FLOOR}<a-sphere radius=".6"></a-sphere>\n\n<p>Below.</p>\n<button>And this</button>`;

  it.each([true, false])("ends where ordinary text begins (while it is written: %s)", (isWriting) => {
    const read = readPage(page, isWriting)!.page;
    expect(read.querySelectorAll("a-scene > *")).toHaveLength(2);
    expect([...read.body.children].map(({ localName }) => localName)).toEqual(["a-scene", "p", "button"]);
  });

  it.each([true, false])("leaves the closing tag of the next scene to that one (while it is written: %s)", (isWriting) => {
    const next = `<a-scene><a-cone></a-cone></a-scene>`;
    const scenesIn = (html: string) => [...readPage(`${html}<p>End</p>`, isWriting)!.page.querySelectorAll("body > *")].map(({ localName, children }) => [localName, children.length]);
    expect(scenesIn(`<a-scene>${FLOOR}${next}`)).toEqual([["a-scene", 1], ["a-scene", 1], ["p", 0]]);
    expect(scenesIn(`<a-scene>${FLOOR}<p>Between</p>${next}`)).toEqual([["a-scene", 1], ["p", 0], ["a-scene", 1], ["p", 0]]);
  });

  it("is left alone when its end comes after all", () => {
    const closed = `<a-scene><p>Inside</p>${FLOOR}</a-scene>`;
    expect(mendPage(closed, false)).toBe(closed);
  });
});

describe("shapes that are never closed", () => {
  it("stand where they were written, and not in one another", () => {
    const inside = `<a-box position="-1 .5 0" scale=".5 1 .5">\n<a-sphere position="0 .5 0" radius=".5">\n<a-cylinder position="1 .5 0">`;
    expect(placesIn(inside)).toEqual([[-1, 0.5, 0], [0, 0.5, 0], [1, 0.5, 0]]);
  });

  it("keep the numbers that are written in them", () => {
    const [bars] = shapesIn("<a-bars>\n3 5\n4 6\n<a-sphere></a-sphere>");
    expect(bars.rowCount).toBe(2);
  });

  it("leave a shape in the one it stands in when all are closed", () => {
    expect(placesIn(`<a-box position="1 0 0"><a-sphere position="1 0 0"></a-sphere></a-box>`)).toEqual([[1, 0, 0], [2, 0, 0]]);
  });

  it("stay in a group, also when the group is never closed", () => {
    expect(placesIn(`<a-entity position="1 0 0"><a-sphere position="1 0 0"></a-sphere>`)[1]).toEqual([2, 0, 0]);
  });

  it("wait for their end while the scene is written", () => {
    const written = `<a-scene><a-box position="1 0 0"><a-sphere position="1 0 0"></a-sphere>`;
    expect(positionOf(readScene(written, true).shapes[1].matrix)).toEqual([2, 0, 0]);
  });
});

describe("a tag of a page inside a scene", () => {
  const written = `<a-scene><a-box label="A"></a-box><label>Speed</label><div>`;
  const endOf = (page: string) => mendPage(page, true).split(/<!--[^]*?-->/).join("").indexOf("</a-scene>");
  it("ends the scene only when no more shapes come after it", () => {
    expect(endOf(written)).toBe(written.indexOf("<label>"));
    const later = `${written}</div><a-sphere></a-sphere>`;
    expect(endOf(later)).toBe(-1);
    expect(endOf(`${later}<p>Text</p><a-scene><a-box></a-box>`)).toBe(`${later}</a-scene>`.indexOf("</a-scene>"));
  });
});

describe("numbers", () => {
  it("may stand without quotes", () => {
    expect(placesIn("<a-sphere position=-1 .5 0 radius=.4></a-sphere><a-sphere position=1 .5 .5 radius=.4></a-sphere>")).toEqual([[-1, 0.5, 0], [1, 0.5, 0.5]]);
    expect(shapesIn("<a-sphere position=-1 .5 0 radius=.4></a-sphere>")[0].size[0]).toBeCloseTo(0.8);
  });

  it("are not taken out of a text", () => {
    const named = `<a-scene><a-box label="set x=1 2 3 here"></a-box></a-scene>`;
    expect(mendPage(named, false)).toBe(named);
  });

  it.each([
    [`<a-box width="50cm" height="1m" depth="400mm"></a-box>`, [0.5, 1, 0.4]],
    [`<a-box width="40%" height="0,4" depth="2"></a-box>`, [0.4, 0.4, 2]],
    [`<a-box size="50cm 1m 40%"></a-box>`, [0.5, 1, 0.4]],
    [`<a-mesh geometry="BoxGeometry(1, 2, 3)"></a-mesh>`, [1, 2, 3]],
    [`<a-mesh geometry="new THREE.SphereGeometry(0.5)"></a-mesh>`, [1, 1, 1]],
    [`<a-sphere diameter="3"></a-sphere>`, [3, 3, 3]],
  ])("of a size: %s", (inside, size) => {
    expect(shapesIn(inside)[0].size.map((value) => Math.round(value * 1000) / 1000)).toEqual(size);
  });

  it("of a field of bars are what they are, also in percent", () => {
    const { shapes } = readScene(`<a-scene><a-bars unit="%">\n40% 80%\n</a-bars></a-scene>`);
    expect(shapes.slice(1).map(({ title }) => title)).toEqual(["40 %", "80 %"]);
  });
});

describe("turns", () => {
  const turnsIn = (inside: string) => shapesIn(inside).map(({ rotation }) => rotation.map((value) => Math.round(value / RADIANS)));

  it("are read as radians when they can be nothing else", () => {
    expect(turnsIn(`<a-plane rotation="-1.5708 0 0"></a-plane><a-box rotation="0 3.14 1.571"></a-box>`)).toEqual([[-90, 0, 0], [0, 180, 90]]);
  });

  it.each([
    ["another turn is in degrees", `<a-box rotation="0 1.571 0"></a-box><a-box rotation="0 45 0"></a-box>`],
    ["an animation is in degrees", `<a-box rotation="0 1.571 0"></a-box><a-box animation="property: rotation; to: 0 360 0"></a-box>`],
    ["it is only near", `<a-box rotation="0 1.6 0"></a-box>`],
  ])("stay degrees when %s", (_, inside) => {
    expect(turnsIn(inside)[0][1]).toBe(2);
  });
});

describe("names and colours", () => {
  it("of other libraries are known", () => {
    const shapes = shapesIn(`<a-dodecahedron radius=".5"></a-dodecahedron><a-box x="-1.2" y=".5" z="1" colour="#4f7a6b"></a-box><a-capsule></a-capsule>`);
    expect(shapes.map(({ kind }) => kind)).toEqual(["sphere", "box", "cylinder"]);
    expect(shapes[1]).toMatchObject({ position: [-1.2, 0.5, 1], color: "#4f7a6b" });
  });
});

describe("one thing fairly far away", () => {
  const far = (label = "") => readScene(`<a-scene>${FLOOR}<a-sphere position="0 .6 0" radius=".6"></a-sphere><a-box position="60 0 0" ${label}></a-box></a-scene>`).stage.room;

  it("does not make the rest tiny, unless it has a name", () => {
    expect(far().radius).toBeLessThan(4);
    expect(far(`label="The Moon"`).radius).toBeGreaterThan(25);
  });

  it("counts when there are only two things", () => {
    expect(readScene(`<a-scene><a-box></a-box><a-box position="60 0 0"></a-box></a-scene>`).stage.room.radius).toBeGreaterThan(25);
  });
});

describe("a page without a mistake", () => {
  it("goes through unchanged, and so does what its scripts write", () => {
    const page = `${pageOf(`<a-box rotation="0 45 0" position="1 2 3"></a-box>\n<a-entity rotation="-90 0 0"><a-cone></a-cone></a-entity>`)}
<script>scene.innerHTML = "<a-scene><a-box position=1 2 3 rotation='0 1.571 0'><p>";</script><!-- <a-scene><p> -->`;
    expect(mendPage(page, false)).toBe(page);
    expect(mendPage(page, true)).toBe(page);
  });
});

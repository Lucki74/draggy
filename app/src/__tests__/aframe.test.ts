// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { standInForAframe } from "../chat/drawing/aframe";

type Loose = HTMLElement & { setAttribute(name: string, value: unknown, part?: unknown): void; object3D: { position: Record<string, number>; rotation: Record<string, number>; scale: Record<string, number>; visible: boolean } };
type Aframe = { registerComponent(name: string, definition: object): void };

const { getAttribute, setAttribute } = Element.prototype;
const written = (element: Element, name: string) => getAttribute.call(element, name);
const box = () => document.querySelector("a-box") as Loose;
const aframe = () => (window as unknown as { AFRAME: Aframe }).AFRAME;
const load = () => document.dispatchEvent(new Event("DOMContentLoaded"));

beforeEach(() => {
  Object.assign(Element.prototype, { getAttribute, setAttribute });
  document.body.innerHTML = `<a-scene><a-box position="1 2 3" color="red"></a-box></a-scene><p></p>`;
  standInForAframe(window);
});

// Every start waits once for the page. Without this the next test would load the one before as well.
afterEach(load);

describe("a script written for A-Frame", () => {
  it.each<[string, () => void, Record<string, string>]>([
    ["a place as an object", () => box().setAttribute("position", { x: 4, y: 5, z: 6 }), { position: "4 5 6" }],
    ["one axis of it", () => box().setAttribute("position", { y: 9 }), { position: "1 9 3" }],
    ["one axis in three parts", () => box().setAttribute("position", "z", -1), { position: "1 2 -1" }],
    ["a material in three parts", () => box().setAttribute("material", "color", "blue"), { color: "blue" }],
    ["a material as an object", () => box().setAttribute("material", { color: "blue", opacity: 0.5 }), { color: "blue", opacity: "0.5" }],
    ["a geometry", () => box().setAttribute("geometry", { radiusBottom: 2 }), { "radius-bottom": "2" }],
    ["an animation", () => box().setAttribute("animation", { property: "rotation", to: { x: 0, y: 360, z: 0 } }), { animation: "property: rotation; to: 0 360 0" }],
    ["plain text", () => box().setAttribute("position", "7 8 9"), { position: "7 8 9" }],
    ["object3D", () => (box().object3D.position.y = 1.5), { position: "1 1.5 3" }],
    ["object3D in radians", () => (box().object3D.rotation.y = Math.PI / 2), { rotation: "0 90 0" }],
    ["object3D out of sight", () => (box().object3D.visible = false), { visible: "false" }],
    ["object3D of a place in A-Frame's other way", () => { box().setAttribute("position", "x: 1; y: 2; z: 3"); box().object3D.position.y += 0.5; }, { position: "1 2.5 3" }],
    ["object3D of a scale in one number", () => { box().setAttribute("scale", "2"); box().object3D.scale.x = 3; }, { scale: "3 2 2" }],
  ])("changes %s", (_, script, attributes) => {
    script();
    for (const [name, value] of Object.entries(attributes)) expect(written(box(), name)).toBe(value);
  });

  it("reads a place as an object and as text", () => {
    const place = box().getAttribute("position") as unknown as string & { y: number };
    expect(place.y).toBe(2);
    expect(place.split(" ")).toEqual(["1", "2", "3"]);
    expect(box().getAttribute("color")).toBe("red");
    expect(box().getAttribute("none")).toBeNull();
  });

  it("leaves everything outside a scene alone", () => {
    const line = document.querySelector("p") as unknown as Loose;
    line.setAttribute("position", { x: 1 });
    expect(line.getAttribute("position")).toBe("[object Object]");
    expect(line.object3D).toBeUndefined();
  });

  it("says once that the scene is loaded, after the page's scripts", () => {
    const scene = document.querySelector("a-scene") as HTMLElement & { hasLoaded: boolean };
    const heard = vi.fn();
    scene.addEventListener("loaded", heard);
    expect(scene.hasLoaded).toBe(false);
    load();
    load();
    expect(scene.hasLoaded).toBe(true);
    expect(heard).toHaveBeenCalledTimes(1);
  });

  it("runs components of the page with their data", () => {
    const init = vi.fn(function (this: { el: Element; data: { speed: number; axis: string; from: string } }) {
      this.el.setAttribute("title", `${this.data.speed} ${this.data.axis} ${this.data.from}`);
    });
    setAttribute.call(box(), "spin", "speed: 3; from: url(a:b)");
    aframe().registerComponent("spin", { schema: { speed: { default: 1 }, axis: { default: "y" } }, init });
    aframe().registerComponent("not a name]", { init });
    load();
    expect(init).toHaveBeenCalledTimes(1);
    expect(written(box(), "title")).toBe("3 y url(a:b)");
  });
});

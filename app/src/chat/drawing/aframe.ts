import { pairsIn, vectorIn } from "./scene/attributes";
import { ONES, ORIGIN } from "./scene/numbers";

/** Models write scripts for a 3D scene the way A-Frame's own examples do. The scene reads plain attributes, so this turns
 * those ways into plain attributes. It runs in the finished page, before the page's own scripts. */

type Attributes = Record<string, unknown>;
type Axes = Record<"x" | "y" | "z", number>;
interface ComponentDefinition {
  schema?: Attributes;
  init?(): void;
  tick?(time: number, delta: number): void;
}
type Component = ComponentDefinition & { el: Element; data: unknown };

const AXES = ["x", "y", "z"] as const;
const VECTORS = ["position", "rotation", "scale"] as const;
type VectorName = (typeof VECTORS)[number];
const isVector = (name: string): name is VectorName => (VECTORS as readonly string[]).includes(name);
/** Their properties are plain attributes of a shape: material.color is color, geometry.radiusTop is radius-top. */
const SPREAD = ["material", "geometry", "light"];
const DEGREES = 180 / Math.PI;

const inScene = (element: Element) => element.localName.startsWith("a-");
const withDashes = (name: string) => name.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`);
const asPairs = (properties: Attributes) =>
  Object.entries(properties)
    .map(([name, value]) => `${name}: ${asText(name, value)}`)
    .join("; ");

function asText(name: string, value: unknown): string {
  if (typeof value !== "object" || value === null || value instanceof String) return String(value);
  const properties = value as Attributes;
  if (AXES.some((axis) => axis in properties)) return AXES.map((axis) => Number(properties[axis]) || (name === "scale" && !(axis in properties) ? 1 : 0)).join(" ");
  return asPairs(properties);
}

export function standInForAframe(view: Window & typeof globalThis): void {
  const { document, performance, requestAnimationFrame } = view;
  const { getAttribute, setAttribute } = view.Element.prototype;
  const read = (element: Element, name: string): string | null => Reflect.apply(getAttribute, element, [name]);
  const write = (element: Element, name: string, value: unknown) => Reflect.apply(setAttribute, element, [name, asText(name, value)]);
  const axesOf = (element: Element, name: VectorName): Axes => {
    const [x, y, z] = vectorIn(read(element, name), name === "scale" ? ONES : ORIGIN);
    return { x, y, z };
  };

  const change = (element: Element, name: string, value: unknown) => {
    const isObject = typeof value === "object" && value !== null && !(value instanceof String);
    if (isObject && isVector(name)) write(element, name, { ...axesOf(element, name), ...value });
    else if (isObject && SPREAD.includes(name)) for (const [property, part] of Object.entries(value)) write(element, withDashes(property), part);
    else write(element, name, value);
  };

  view.Element.prototype.setAttribute = function (this: Element, name: string, value: unknown, part?: unknown) {
    if (!inScene(this)) Reflect.apply(setAttribute, this, [name, value]);
    // Three parts name one property: setAttribute("material", "color", "red").
    else if (part === undefined) change(this, name, value);
    else change(this, name, { [String(value)]: part });
  } as Element["setAttribute"];

  // A-Frame gives a place as an object. This one is still the text as well, for whoever splits it.
  view.Element.prototype.getAttribute = function (this: Element, name: string) {
    const text = read(this, name);
    if (text === null || !isVector(name) || !inScene(this)) return text;
    return Object.assign(new String(text), axesOf(this, name)) as unknown as string;
  };

  /** Three numbers that write themselves back into the attribute. */
  const linked = (element: Element, name: VectorName, unit = 1) => {
    const vector = { set: (x: number, y: number, z: number) => write(element, name, { x: x * unit, y: y * unit, z: z * unit }) };
    for (const axis of AXES) {
      Object.defineProperty(vector, axis, {
        get: () => axesOf(element, name)[axis] / unit,
        set: (value: number) => write(element, name, { ...axesOf(element, name), [axis]: value * unit }),
      });
    }
    return vector;
  };
  let isLoaded = false;
  const define = (name: string, get: (element: Element) => unknown) =>
    Object.defineProperty(view.HTMLElement.prototype, name, {
      configurable: true,
      get(this: Element) {
        return inScene(this) ? get(this) : undefined;
      },
      // A page may keep something of its own under this name.
      set(this: Element, value: unknown) {
        Object.defineProperty(this, name, { value, writable: true, configurable: true });
      },
    });
  define("hasLoaded", () => isLoaded);
  define("sceneEl", (element) => element.closest("a-scene"));
  define("emit", (element) => (name: string, detail?: unknown, bubbles = true) => element.dispatchEvent(new view.CustomEvent(name, { detail, bubbles })));
  define("object3D", (element) => ({
    position: linked(element, "position"),
    rotation: linked(element, "rotation", DEGREES),
    scale: linked(element, "scale"),
    get visible() {
      return read(element, "visible") !== "false";
    },
    set visible(isVisible: boolean) {
      write(element, "visible", isVisible);
    },
  }));

  const definitions = new Map<string, ComponentDefinition>();
  const dataOf = (written: string, schema: Attributes) => {
    if ("default" in schema) return written || schema.default;

    const defaults = Object.entries(schema).map(([name, property]) => [name, (property as Attributes | undefined)?.default]);
    const values = Object.entries(pairsIn(written)).filter(([name]) => name).map(([name, value]) => [name, value !== "" && !Number.isNaN(Number(value)) ? Number(value) : value]);
    return Object.fromEntries([...defaults, ...values]);
  };
  const startComponents = () => {
    const ticking: Component[] = [];
    for (const [name, definition] of definitions) {
      for (const element of document.querySelectorAll(`a-scene[${name}], a-scene [${name}]`)) {
        const component: Component = Object.assign(Object.create(definition), { el: element, data: dataOf(read(element, name) ?? "", definition.schema ?? {}) });
        component.init?.();
        if (component.tick) ticking.push(component);
      }
    }
    if (!ticking.length) return;
    let before = performance.now();
    const tick = (time: number) => {
      for (const component of ticking) component.tick?.(time, time - before);
      before = time;
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  };
  const register = (name: string, definition: ComponentDefinition) => {
    if (/^[\w-]+$/.test(name)) definitions.set(name.toLowerCase(), definition);
  };
  const nothing = () => {};
  const convert = { degToRad: (degrees: number) => degrees / DEGREES, radToDeg: (radians: number) => radians * DEGREES };
  Object.assign(view, {
    AFRAME: { registerComponent: register, registerPrimitive: nothing, registerSystem: nothing, registerShader: nothing, components: {}, THREE: { MathUtils: convert, Math: convert } },
  });

  document.addEventListener(
    "DOMContentLoaded",
    () => {
      isLoaded = true;
      startComponents();
      for (const element of document.querySelectorAll("a-scene, a-scene *")) if (inScene(element)) element.dispatchEvent(new view.CustomEvent("loaded"));
    },
    { once: true },
  );
}

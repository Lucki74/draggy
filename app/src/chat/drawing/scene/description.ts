import { measureAlone, numbersIn, pairsIn, selectorIn, vectorIn } from "./attributes";
import { FIRST_SERIES } from "./colors";
import { finite, LIMITS, notZero } from "./limits";
import type { MeshKind } from "./meshes";
import { clamp, mapVector, ONES, ORIGIN, RADIANS, subtract, type Vector } from "./numbers";
import { pipeThrough, smoothPlaces, springPlaces } from "./pipes";
import type { Motion, ShapeDescription, ShapeKind } from "./shape";

/** What one element asks for, in A-Frame's names. Anything it leaves out has A-Frame's default. */

const KINDS = new Map<string, Kind>([
  ["a-box", "box"],
  ["a-cube", "box"],
  ["a-cuboid", "box"],
  ["a-sphere", "sphere"],
  ["a-ball", "sphere"],
  ["a-tetrahedron", "sphere"],
  ["a-octahedron", "sphere"],
  ["a-dodecahedron", "sphere"],
  ["a-icosahedron", "sphere"],
  ["a-cylinder", "cylinder"],
  ["a-capsule", "cylinder"],
  ["a-cone", "cone"],
  ["a-gear", "gear"],
  ["a-torus", "torus"],
  ["a-torus-knot", "torus"],
  ["a-ring", "ring"],
  ["a-circle", "circle"],
  ["a-plane", "plane"],
  ["a-line", "line"],
  ["a-tube", "pipe"],
  ["a-spring", "pipe"],
  ["a-surface", "land"],
  ["a-bars", "bars"],
  ["a-light", "light"],
  ["a-text", "text"],
  ["a-entity", "group"],
  ["a-mesh", "group"],
  ["a-sky", "sky"],
  ["a-camera", "camera"],
]);
type Kind = ShapeKind | "camera" | "sky";
export const kindOf = (element: Element): Kind | null => KINDS.get(element.localName) ?? null;
export const isShapeKind = (kind: Kind | null | undefined): kind is ShapeKind => Boolean(kind) && kind !== "sky" && kind !== "camera";

/** Small models leave the shape of an entity out. A colour and a radius make a ball, a colour and a width a box. */
function guessKind(element: Element): ShapeKind {
  const has = (...names: string[]) => names.some((name) => element.hasAttribute(name));
  if (/light|camera|ground|sky|scene/i.test(`${element.id} ${element.getAttribute("class")}`)) return "group";
  if (has("radius")) return "sphere";
  if (has("a-box", "box", "width", "depth") || /(width|height|depth)\s*:/.test(element.getAttribute("geometry") ?? "")) return "box";
  return has("color") && !element.children.length ? "sphere" : "group";
}

function kindOfEntity(element: Element, primitive: string | undefined): ShapeKind {
  const kind = KINDS.get(`a-${primitive}`);
  if (isShapeKind(kind)) return kind;
  if (element.hasAttribute("light")) return "light";
  return element.hasAttribute("text") ? "text" : guessKind(element);
}

/** What three.js calls the numbers of its forms, in their order. */
const GEOMETRY_NUMBERS: Record<string, string[]> = {
  box: ["width", "height", "depth"],
  sphere: ["radius"],
  cylinder: ["radius-top", "radius-bottom", "height"],
  cone: ["radius-bottom", "height"],
  torus: ["radius", "radius-tubular"],
  plane: ["width", "height"],
};
/** "primitive: sphere; radius: 0.5", or "SphereGeometry(0.5)" as a script would write it. */
function geometryOf(element: Element): Partial<Record<string, string>> {
  const written = element.getAttribute("geometry");
  const [, name, numbers] = written?.match(/(\w+?)(?:Buffer)?Geometry\s*\(([^)]*)/) ?? [];
  if (!name) return pairsIn(written);
  const primitive = name.toLowerCase();
  const parts = numbers.split(",");
  return { primitive, ...Object.fromEntries((GEOMETRY_NUMBERS[primitive] ?? []).slice(0, parts.length).map((key, index) => [key, parts[index]])) };
}

/** One attribute, wherever it was written: alone, or in `geometry`, `material` or `light`. */
interface Attributes {
  text(name: string): string | null;
  number(name: string, fallback: number): number;
  vector(name: string, fallback: Vector): Vector;
}

/** "red|blue|green": every copy of a repeated shape takes the next one. */
const partFor = (copy: number, text: string | null) => {
  if (!text?.includes("|")) return text;
  const parts = text.split("|");
  return parts[copy % parts.length].trim();
};

function attributesOf(element: Element, copy: number): Attributes {
  const geometry = geometryOf(element);
  const [material, light] = ["material", "light"].map((name) => pairsIn(element.getAttribute(name)));
  const text = (name: string) => {
    const inCapitals = name.replace(/-(\w)/, (_, letter: string) => letter.toUpperCase());
    const written = element.getAttribute(name) ?? geometry[name] ?? geometry[inCapitals] ?? material[name] ?? light[name];
    return partFor(copy, written ?? (name === "color" ? (element.getAttribute("material-color") ?? element.getAttribute("colour")) : null));
  };
  return {
    text,
    number: (name, fallback) => finite(measureAlone(text(name) ?? ""), fallback),
    vector: (name, fallback) => vectorIn(text(name), fallback),
  };
}

/** The form alone: what mesh it is, from which numbers, and how far it is stretched. */
type Form = Pick<ShapeDescription, "size"> & Partial<ShapeDescription> & { mesh: MeshKind | null };

const angle = ({ number }: Attributes, name: string, fallback: number) => clamp(number(name, fallback), -360, 360);
const roundPart = (attributes: Attributes) => [
  angle(attributes, "theta-start", 0),
  angle(attributes, "theta-length", 360),
  attributes.text("open-ended") === "true" ? 1 : 0,
];
const radiusOf = ({ number }: Attributes, fallback = 1) => Math.max(LIMITS.smallest, number("radius", number("diameter", 2 * fallback) / 2));

function boxForm(element: Element, attributes: Attributes): Form {
  const { number, vector } = attributes;
  if (element.hasAttribute("size")) return { mesh: "box", size: vector("size", ONES) };
  const side = element.hasAttribute("radius") ? radiusOf(attributes) * 2 : 1;
  return { mesh: "box", size: [number("width", side), number("height", side), number("depth", side)] };
}

function sphereForm(attributes: Attributes): Form {
  const width = radiusOf(attributes) * 2;
  const size: Vector = [width, width, width];
  const measures = [angle(attributes, "phi-start", 0), angle(attributes, "phi-length", 360), angle(attributes, "theta-start", 0), angle(attributes, "theta-length", 180)];
  const isWhole = Math.abs(measures[1]) >= 360 && !measures[2] && measures[3] >= 180;
  return isWhole ? { mesh: "sphere", size } : { kind: "dome", mesh: "dome", size, measures };
}

function gearForm(attributes: Attributes): Form {
  const { number } = attributes;
  const radius = radiusOf(attributes);
  const teeth = clamp(Math.round(number("teeth", 20)), 4, LIMITS.teeth);
  const tooth = (2 * radius) / teeth;
  const depth = notZero(number("depth", number("height", 0.2)));
  const hole = clamp(number("hole", 0), 0, Math.max(0, radius - 1.3 * tooth));
  const rim = number("rim", 0);
  return { mesh: "gear", size: ONES, measures: [teeth, radius, depth, hole, rim > 0 ? Math.max(rim, radius + 1.3 * tooth) : 0] };
}

function lineForm({ text, number }: Attributes): Form {
  const start = vectorIn(text("start") ?? text("from"), ORIGIN);
  const end = vectorIn(text("end") ?? text("to"), [0, 1, 0]);
  const way = subtract(end, start);
  const length = Math.hypot(...way) || LIMITS.smallest;
  const width = number("width", 0.06);
  return {
    mesh: "tube",
    size: [width / 2, length, width / 2],
    measures: [1, 1],
    position: mapVector(start, (value, axis) => (value + end[axis]) / 2),
    rotation: [Math.acos(clamp(way[1] / length, -1, 1)), Math.atan2(way[0] / length, way[2] / length), 0],
  };
}

function pipeForm(element: Element, attributes: Attributes): Form {
  const { text, number } = attributes;
  if (element.localName === "a-spring") {
    const spring = { turns: clamp(number("turns", 6), 0.5, LIMITS.springTurns), radius: radiusOf(attributes) };
    const radius = Math.max(LIMITS.smallest, number("width", 0.06) / 2);
    return { mesh: "pipe", size: ONES, spring, ...pipeThrough(springPlaces(spring, number("height", 1)), radius) };
  }
  const numbers = numbersIn(text("path"), LIMITS.pathPlaces * 3);
  const places = Array.from({ length: Math.floor(numbers.length / 3) }, (_, index): Vector => [numbers[index * 3], numbers[index * 3 + 1], numbers[index * 3 + 2]]);
  return { mesh: "pipe", size: ONES, ...pipeThrough(smoothPlaces(places), radiusOf(attributes, 0.05)) };
}

function fieldForm(mesh: "land" | null, { text, number }: Attributes): Form {
  const measure = (name: string, fallback: number) => Math.abs(notZero(number(name, fallback)));
  const colors = (text("colors") ?? "").match(/[^\s,(]+(\([^)]*\))?/g) ?? [text("color") ?? FIRST_SERIES];
  return { mesh, size: ONES, field: { size: [measure("width", 8), measure("height", 2.5), measure("depth", 6)], colors } };
}

function formOf(element: Element, kind: ShapeKind, attributes: Attributes): Form {
  const { number } = attributes;
  switch (kind) {
    case "box":
      return boxForm(element, attributes);
    case "sphere":
    case "dome":
      return sphereForm(attributes);
    case "cylinder": {
      const radius = radiusOf(attributes);
      return { mesh: "tube", size: [radius, number("height", 1), radius], measures: [1, 1, ...roundPart(attributes)] };
    }
    case "cone": {
      const radii = [Math.abs(number("radius-top", 0)), Math.abs(number("radius-bottom", number("radius", 1)))];
      return { mesh: "tube", size: [1, number("height", 1), 1], measures: [...radii, ...roundPart(attributes)] };
    }
    case "gear":
      return gearForm(attributes);
    case "torus":
      return { mesh: "torus", size: ONES, measures: [radiusOf(attributes), Math.max(LIMITS.smallest, number("radius-tubular", 0.2)), angle(attributes, "arc", 360)] };
    case "ring":
      return { mesh: "ring", size: ONES, measures: [Math.abs(number("radius-inner", 0.8)), Math.abs(number("radius-outer", 1.2))].sort((a, b) => a - b) };
    case "circle":
      return { mesh: "ring", size: ONES, measures: [0, radiusOf(attributes)] };
    case "plane":
      return { mesh: "plane", size: [number("width", 1), number("height", 1), 1] };
    case "line":
      return lineForm(attributes);
    case "pipe":
      return pipeForm(element, attributes);
    case "land":
      return fieldForm("land", attributes);
    case "bars":
      return fieldForm(null, attributes);
    case "light":
    case "group":
    case "text":
      return { mesh: null, size: ONES };
  }
}

/** object3D.position.y is position.y, and material.color is color. Nothing else can move here, so the rest is left out. */
const MOVABLE = /(?:^|\.)((?:position|rotation|scale)(?:\.[xyz])?|color|intensity|opacity)$/;

function motionIn(text: string): Motion | null {
  const { property: written = "rotation", from, to = "", dur, loop, dir, easing = "", slider } = pairsIn(text);
  const property = written.match(MOVABLE)?.[1];
  if (!property) return null;
  const selector = selectorIn(slider);
  const [low, high] = (slider ?? "")
    .trim()
    .split(/\s+/)
    .slice(1, 3)
    .map((value) => finite(Number(value)));
  return {
    property,
    from: from ? vectorIn(from, ORIGIN) : null,
    to: vectorIn(to, ORIGIN),
    fromColor: from,
    toColor: to,
    duration: Math.max(1, finite(Number(dur)) || 1000),
    loops: loop === "true" ? Infinity : Math.max(0, finite(Number(loop))) || 1,
    isAlternating: dir === "alternate",
    easing,
    control: selector ? { selector, low, high } : null,
  };
}

const motionsOf = (element: Element) =>
  [...element.attributes]
    .slice(0, LIMITS.attributes)
    .filter(({ name }) => name.startsWith("animation"))
    .slice(0, LIMITS.animations)
    .map(({ value }) => motionIn(value))
    .filter((motion) => motion !== null);

function endsOf({ text }: Attributes, kind: ShapeKind): [string, string] | undefined {
  const [start, end] = [text("start") ?? text("from"), text("end") ?? text("to")];
  const isNamed = (place: string | null) => /^\s*[#.][a-z_]/i.test(place ?? "");
  const isBetween = kind === "pipe" || (kind === "line" && (isNamed(start) || isNamed(end)));
  return end && isBetween ? [start ?? "0 0 0", end] : undefined;
}

/** `copy` counts the copies of a repeated element from 0. */
export function describeShape(element: Element, written: ShapeKind, copy: number): ShapeDescription {
  const attributes = attributesOf(element, copy);
  const { text, number, vector } = attributes;
  const kind = written === "group" ? kindOfEntity(element, geometryOf(element).primitive) : written;
  // Black is what A-Frame writes for no glow at all.
  const emissive = /^(#000|#000000|black)$/i.test(text("emissive") ?? "") ? null : text("emissive");
  const isNamedAgain = copy > 0 && !element.getAttribute("label")?.includes("|");
  const label = text("label") ?? (kind === "text" ? text("value") ?? pairsIn(element.getAttribute("text")).value : null) ?? "";
  const form = formOf(element, kind, attributes);
  const position = vector("position", [number("x", 0), number("y", 0), number("z", 0)]);
  const description: ShapeDescription = {
    kind,
    measures: [],
    ...form,
    // A line has its middle between its ends. Its own position moves both of them.
    position: mapVector(position, (value, axis) => value + (form.position?.[axis] ?? 0)),
    rotation: form.rotation ?? mapVector(vector("rotation", ORIGIN), (degrees) => degrees * RADIANS),
    color: emissive && emissive !== "true" ? emissive : text("color") ?? (kind === "light" ? "#fff" : FIRST_SERIES),
    opacity: clamp(number("opacity", 1)),
    isGlowing: Boolean(emissive) || text("shader") === "flat",
    isHidden: text("visible") === "false",
    label: isNamedAgain ? "" : label.slice(0, LIMITS.labelCharacters),
    title: (partFor(copy, element.getAttribute("title")) ?? "").slice(0, LIMITS.labelCharacters),
    motions: motionsOf(element),
    footWidth: 0,
    countsForView: element.getAttribute("fit") !== "false",
    ends: endsOf(attributes, kind),
    size: mapVector(form.size, notZero),
    scale: mapVector(vector("scale", ONES), notZero),
  };
  description.standsOn = selectorIn(text("on")) ?? undefined;
  if (description.standsOn) description.footWidth = number("foot", 0);
  if (kind === "plane") description.mayLie = !position[1] && !element.closest("[rotation]") && !element.closest("[animation]");
  if (kind === "light") {
    const type = text("type") ?? "directional";
    // A directional light with a place is the sun.
    description.light = { type, power: number("intensity", 1), isSun: type === "directional" && position.some(Boolean) };
  }
  return description;
}

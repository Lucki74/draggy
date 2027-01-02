import { namesOf, numberOf, numbersIn, vectorIn } from "./attributes";
import { backgroundIn } from "./colors";
import { describeShape, isShapeKind, kindOf } from "./description";
import { LIMITS } from "./limits";
import { OWN } from "./marks";
import { detailFor, LEAST_DETAIL, triangleCount } from "./meshes";
import { anglesOf, clamp, compose, IDENTITY, mapVector, multiply, ONES, ORIGIN, positionOf, RADIANS, type Vector } from "./numbers";
import { type Shape, type ShapeDescription, weighs } from "./shape";
import type { Stage } from "./stage";
import { noteTurn } from "./turning";

/** Turns the elements of a scene into shapes, again and again while the reply is written. What was there before stays the
 * same shape. */

/** The shapes of one reading arrive one after another, but never far behind the text. */
const LONGEST_GAP = 48;
const LONGEST_ROW = 420;
const LONG_AGO = -1e4;

export interface Reader {
  /** `isWriting` while the text still arrives: then only finished rows count. */
  read(scene: Element, isWriting: boolean): void;
  /** These shapes already stood in another copy of the scene. They do not arrive again. */
  keep(keys: Iterable<string>): void;
  /** When the last shape began to arrive. */
  lastBirth(): number;
}

/** repeat="8" step="1 0 0" turn="0 45 0": every copy stands one step further and is turned once more. In a group the turn
 * goes round the middle of the group. */
function moveCopy(description: ShapeDescription, element: Element, copy: number, isInGroup: boolean): void {
  const step = vectorIn(element.getAttribute("step"), ORIGIN);
  const turn = mapVector(vectorIn(element.getAttribute("turn"), ORIGIN), (degrees) => degrees * copy * RADIANS);
  if (isInGroup && description.position.some(Boolean)) {
    const turned = multiply(compose(ORIGIN, turn, ONES), compose(description.position, description.rotation, ONES));
    description.position = positionOf(turned);
    description.rotation = anglesOf(turned);
  } else description.rotation = mapVector(description.rotation, (value, axis) => value + turn[axis]);
  description.position = mapVector(description.position, (value, axis) => value + step[axis] * copy);
}

const newShape = (description: ShapeDescription, key: string, source: string, element: Element, parent: Shape | null): Shape => ({
  ...description,
  key,
  source,
  element,
  parent,
  copy: 0,
  bornAt: Infinity,
  isDriven: false,
  order: 0,
  placement: null,
  placementBefore: null,
  shownPlacement: null,
  matrix: IDENTITY,
  fullMatrix: IDENTITY,
  yaw: 0,
  isAtRest: false,
  hasMoved: true,
  lift: 0,
  isGone: false,
  isTied: false,
  rowCount: 0,
  rowsText: null,
  risen: 0,
  isFlat: false,
  isGround: false,
  outward: null,
  isInWay: false,
});

type Optional = { [Name in keyof ShapeDescription]-?: undefined extends ShapeDescription[Name] ? Name : never }[keyof ShapeDescription];
/** What a description may leave out. Another element in the same place must not keep it from the one before. */
const LEFT_OUT: Record<Optional, undefined> = {
  shift: undefined,
  halfSize: undefined,
  spring: undefined,
  ends: undefined,
  standsOn: undefined,
  field: undefined,
  ramp: undefined,
  light: undefined,
  mayLie: undefined,
};

/** An element was changed. The shape glides to what it is now, from where it is on the screen. */
function change(shape: Shape, description: ShapeDescription, source: string, clock: number): void {
  const { shownPlacement, shownColor, changedAt } = shape;
  const isDriven = changedAt !== undefined && clock - changedAt < 150;
  if (isDriven) noteTurn(shape, description.rotation);
  // The first turn of many looks like any other change. From then on a round thing is measured as round.
  else if (`${description.rotation}` !== `${shape.rotation}`) shape.turnedBetween ??= [description.rotation, description.rotation];
  Object.assign(shape, LEFT_OUT, description, {
    source,
    land: undefined,
    axis: undefined,
    length: undefined,
    rowCount: 0,
    lift: 0,
    placement: shownPlacement,
    placementBefore: null,
    restingColor: shownColor,
    colorBefore: undefined,
    isAtRest: false,
    rowsText: null,
    written: undefined,
    isDriven,
    changedAt: clock,
  });
}

/** The rows of numbers in a surface or a field of bars. The last line of a text that still arrives may be half a line. */
function rowsIn(element: Element, isWriting: boolean): number[][] {
  const lines = (element.textContent ?? "").split(/[\n;]/);
  const finished = isWriting && !element.nextElementSibling ? lines.slice(0, -1) : lines;
  return finished
    .slice(0, LIMITS.rowsOrColumns)
    .filter((line) => /\d/.test(line))
    .map((line) => numbersIn(line, LIMITS.rowsOrColumns))
    .filter((row) => row.length);
}

/** A surface needs rows of the same length. A short one goes on with its last number. */
function evenRows(rows: number[][]): number[][] {
  const columns = Math.max(0, ...rows.map((row) => row.length));
  if (columns < 2) return [];
  return rows.slice(0, Math.floor(LIMITS.surfaceCells / columns)).map((row) => Array.from({ length: columns }, (_, column) => row[column] ?? row[row.length - 1]));
}

/** How many rows the whole will have, so that nothing moves while they come. */
const wholeCount = (element: Element, rowCount: number) =>
  Math.max(rowCount, clamp(Math.trunc(numberOf(element, "count")), 0, LIMITS.rowsOrColumns) || namesOf(element, "rows").length);

function readLand(shape: Shape, element: Element, rows: number[][]): void {
  shape.rowCount = rows.length;
  shape.isAtRest = false;
  if (rows.length < 2 || !shape.field) return;
  const [width, height, depth] = shape.field.size;
  const share = (rows.length - 1) / Math.max(1, wholeCount(element, rows.length) - 1);
  const limit = (name: "min" | "max") => (element.hasAttribute(name) ? numberOf(element, name) : Math[name](...rows.map((row) => Math[name](...row))));
  const base = Math.max(0, numberOf(element, "base"));
  shape.land = { rows, width, height, depth: depth * share, low: limit("min"), high: limit("max"), base };
  shape.measures = [rows.length, rows[0].length, width, height, depth * share, base];
  shape.shift = [0, 0, (-depth / 2) * (1 - share)];
}

/** What of a bar is the same for all of them. */
const BAR: Omit<ShapeDescription, "countsForView" | "position" | "ramp" | "size" | "title"> = {
  kind: "box",
  mesh: "box",
  measures: [],
  rotation: ORIGIN,
  scale: ONES,
  color: "",
  opacity: 1,
  isGlowing: false,
  isHidden: false,
  label: "",
  motions: [],
  footWidth: 0,
};

interface Bar {
  name: string;
  source: string;
  description: ShapeDescription;
}

/** One box for each number, and the names along two edges. */
function readBars(shape: Shape, element: Element, rows: number[][]): Bar[] {
  if (!shape.field) return [];
  const { size, colors } = shape.field;
  const [rowNames, columnNames, unit] = [namesOf(element, "rows"), namesOf(element, "cols"), element.getAttribute("unit") ?? ""];
  const rowCount = wholeCount(element, rows.length);
  const columnCount = Math.max(1, ...rows.map((row) => row.length));
  const top = Math.max(0, numberOf(element, "max")) || Math.max(...rows.map((row) => Math.max(...row)), 1e-9);
  const [width, depth] = [size[0] / columnCount, size[2] / Math.max(1, rowCount)];
  const across = (column: number) => (column + 0.5) * width - size[0] / 2;
  const along = (row: number) => (row + 0.5) * depth - size[2] / 2;
  const rampAt = (share: number) => {
    const place = share * (colors.length - 1);
    const from = Math.min(colors.length - 1, Math.floor(place));
    return { from: colors[from], to: colors[Math.min(colors.length - 1, from + 1)], share: place - from };
  };
  shape.axis = [
    ...rowNames.map((text, row) => ({ text, place: [-size[0] / 2 - 0.2, 0, along(row)] satisfies Vector, isRow: true, isShown: row < rows.length })),
    ...columnNames.map((text, column) => ({ text, place: [across(column), 0, size[2] / 2 + 0.25] satisfies Vector, isRow: false, isShown: rows.length > 0 })),
  ];
  const drawn = rows.slice(0, Math.ceil(LIMITS.shapes / columnCount));
  return drawn.flatMap((row, rowIndex) =>
    row.map((value, column): Bar => {
      const share = clamp(value / top);
      const height = share * size[1];
      return {
        name: `${rowIndex}.${column}`,
        source: `${value}/${top}/${columnCount}/${rowCount}/${size}/${colors}`,
        description: {
          ...BAR,
          countsForView: shape.countsForView,
          position: [across(column), Math.max(0.012, height / 2), along(rowIndex)],
          size: [width * 0.8, Math.max(0.024, height), depth * 0.8],
          ramp: rampAt(share),
          title: [rowNames[rowIndex], columnNames[column], `${value}${unit && " "}${unit}`].filter(Boolean).join(", "),
        },
      };
    }),
  );
}

/** The element with this key. Every reading of a text comes in a page of its own, and an old page is not to be kept. */
function elementAt(scene: Element, key: string): Element | undefined {
  let element: Element | undefined = scene;
  // A bar stands in the element of its field, and its name has a point in it.
  for (const name of key.split("/").slice(1)) if (!name.includes(".")) element = element?.children[parseInt(name)];
  return element;
}

export function createReader(stage: Stage): Reader {
  const { shapes } = stage;
  const known = new Set<string>();
  /** How many children of an element are complete and read. */
  const settled = new Map<string, number>();
  /** The name of each element among its neighbours, once a page is finished. */
  const names = new WeakMap<Element, string>();
  let lastBirth = LONG_AGO;
  let sky: string | null = null;
  let triangles = 0;

  /** In a finished page a shape is known by its element, so nothing takes the place of a neighbour that goes. A new element
   * gets the name of its place, and with it the shape of one that is gone: a scene written anew only glides. */
  const nameAll = (children: Element[]): string[] => {
    const holders = new Map<string, Element>();
    for (const child of children) {
      const name = names.get(child);
      if (name !== undefined && !holders.has(name)) holders.set(name, child);
    }
    return children.map((child, index) => {
      const known = names.get(child);
      if (known !== undefined && holders.get(known) === child) return known;
      let name = `${index}`;
      for (let i = 1; holders.has(name); i += 1) name = `${index}~${i}`;
      holders.set(name, child);
      names.set(child, name);
      return name;
    });
  };

  const read = (scene: Element, isWriting: boolean) => {
    const seen = new Set<string>();
    const fresh: Shape[] = [];
    let isFull = false;
    stage.named.clear();
    if (!isWriting) {
      stage.lamps = [];
      settled.clear();
      sky = null;
      triangles = 0;
    }

    const put = (key: string, source: string, element: Element, parent: Shape | null, describe: () => ShapeDescription): Shape | null => {
      let shape = shapes.get(key);
      if (!shape && (isWriting ? shapes.size : seen.size) >= LIMITS.shapes) {
        isFull = true;
        return null;
      }
      seen.add(key);
      const isNew = !shape;
      if (!shape) {
        shape = newShape(describe(), key, source, element, parent);
        shapes.set(key, shape);
        fresh.push(shape);
      } else if (shape.source !== source) change(shape, describe(), source, stage.clock);
      shape.element = element;
      if (shape.parent !== parent) Object.assign(shape, { parent, isAtRest: false });
      if (isNew || !isWriting) triangles += weighs(shape) ? triangleCount(shape, LEAST_DETAIL) : 0;
      if (triangles > LIMITS.triangles) isFull = true;
      return shape;
    };

    const readRows = (shape: Shape, element: Element) => {
      if (shape.kind === "land" && shape.rowsText === element.textContent && !isWriting) return;
      shape.rowsText = isWriting ? null : element.textContent;
      const rows = rowsIn(element, isWriting);
      if (shape.kind === "land") {
        const even = evenRows(rows);
        if (shape.rowCount !== even.length || !isWriting) readLand(shape, element, even);
        return;
      }
      shape.rowCount = rows.length;
      for (const { name, source, description } of readBars(shape, element, rows)) put(`${shape.key}/${name}`, source, element, shape, () => description);
    };

    const readElement = (element: Element, key: string, parent: Shape | null, index: number, count: number) => {
      if (element.getAttribute(OWN) === "") return;
      const kind = kindOf(element);
      if (kind === "sky") sky = backgroundIn(stage.view, element.getAttribute("color"));
      if (!isShapeKind(kind)) return readChildren(element, key, parent);
      const copy = (parent?.copy ?? 0) * count + index;
      const source = [...element.attributes].map(({ name, value }) => `${name}=${value}`).join("\n");
      const shape = put(key, source, element, parent, () => {
        const description = describeShape(element, kind, copy);
        if (index) moveCopy(description, element, index, parent?.kind === "group");
        return description;
      });
      if (!shape) return;
      shape.copy = copy;
      if (shape.kind === "land" || shape.kind === "bars") readRows(shape, element);
      if (shape.kind === "light" && !stage.lamps.includes(shape)) stage.lamps.push(shape);
      // A name or a light holds nothing. What stands in it comes after a tag that was never closed.
      readChildren(element, key, shape.kind === "text" || shape.kind === "light" ? parent : shape);
    };

    const readChildren = (element: Element, path: string, parent: Shape | null) => {
      if (element.localName === "form" || path.split("/").length > LIMITS.depth) return;
      const children = [...element.children].slice(0, LIMITS.shapes);
      const own = isWriting ? null : nameAll(children);
      // Only the last tag of each level can still change, as the text only grows. The last reading looks at all.
      const before = isWriting ? (settled.get(path) ?? 0) : 0;
      const first = before > children.length ? 0 : before;
      if (isWriting) settled.set(path, Math.max(0, children.length - 1));
      for (const [index, child] of children.entries()) {
        if (index < first) continue;
        // What is no shape does not count as one, so nothing would ever stop its copies.
        const copies = isShapeKind(kindOf(child)) ? clamp(Math.trunc(numberOf(child, "repeat")), 1, LIMITS.shapes) : 1;
        for (let k = 0; k < copies && !isFull; k += 1) readElement(child, `${path}/${own?.[index] ?? index}${k ? `*${k}` : ""}`, parent, k, copies);
      }
    };

    readChildren(scene, "", null);
    stage.sky = sky ?? backgroundIn(stage.view, scene.getAttribute("background"));
    if (!isWriting) keepOnly(seen);
    for (const shape of shapes.values()) if (shape.element.ownerDocument !== scene.ownerDocument) shape.element = elementAt(scene, shape.key) ?? shape.element;
    cutAsFineAsPossible();
    arrive(fresh);
  };

  /** What is left stands in the order of the page, and what a shape stands in comes before it. */
  const keepOnly = (seen: ReadonlySet<string>) => {
    const before = new Map(shapes);
    if (before.size > seen.size) stage.areShadowsOld = true;
    shapes.clear();
    for (const key of seen) shapes.set(key, before.get(key) as Shape);
  };

  const cutAsFineAsPossible = () => {
    const all = [...shapes.values()];
    all.forEach((shape, order) => (shape.order = order));
    const detail = detailFor(all.filter(weighs));
    if (detail !== stage.detail) stage.areShadowsOld = true;
    stage.detail = detail;
  };

  const arrive = (fresh: Shape[]) => {
    const gap = Math.min(LONGEST_GAP, LONGEST_ROW / Math.max(1, fresh.length));
    let next = Math.max(stage.clock, lastBirth + gap);
    for (const shape of fresh) {
      shape.bornAt = stage.isStill || known.has(shape.key) ? LONG_AGO : next;
      if (shape.bornAt === LONG_AGO || shape.kind === "group" || shape.kind === "light") continue;
      lastBirth = next;
      next += gap;
    }
  };

  const keep = (keys: Iterable<string>) => {
    for (const key of keys) {
      known.add(key);
      const shape = shapes.get(key);
      if (shape) shape.bornAt = LONG_AGO;
    }
  };

  return { read, keep, lastBirth: () => lastBirth };
}

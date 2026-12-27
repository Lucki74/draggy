import { clamp, compose, depthOf, invert, mapVector, type Matrix, mix, normalize, ONES, ORIGIN, transform, type Vector } from "./numbers";
import { type Body, bodiesOf, isBetween } from "./pointing";
import { type AxisName, halfSizeOf, isDrawn, isShown, middleOf, reachOf, type Shape } from "./shape";
import type { Stage } from "./stage";

/** The names in a scene. They are plain text over the picture, so they stay sharp and never turn with it. */

const NAME_LOOK = `position:absolute;left:0;top:0;white-space:nowrap;will-change:transform;border-radius:8px;
text-shadow:0 0 2px var(--canvas),0 0 4px var(--canvas);background:color-mix(in srgb,var(--canvas) 50%,transparent);
box-shadow:0 0 5px 3px color-mix(in srgb,var(--canvas) 50%,transparent)`;
const TITLE_LOOK = `position:absolute;left:0;top:0;padding:.25rem .5rem;border-radius:6px;background:var(--raised);
border:1px solid var(--line);white-space:nowrap;opacity:0;transition:opacity 120ms`;
/** In pixels. A longer name ends in dots, and the description of the scene has all of it. */
const WIDEST_NAME = 224;
/** A name stands this many pixels above its shape, and is about this high. */
const ABOVE = 5;
const HALF_NAME = 9;
const HIGHEST = 21;

/** Further out of the picture than this a place has no name, or all of them would stand along the edge. */
const OUTSIDE = 14;

/** One text on the screen. */
interface Sign {
  element: HTMLElement;
  text: string;
  /** Measured once: asking for it makes the browser lay out the page. */
  width: number;
}
interface Name extends Sign {
  /** Something stands in front of it. */
  isBehind: boolean;
  /** That, or a nearer name is in its place, or it is out of the picture. */
  isCovered: boolean;
  strength?: number;
}
interface Axis {
  signs: Sign[];
  /** The sides of the field where its names stand, and how strong they are there. */
  sides: [x: number, z: number];
  strengths: [columns: number, rows: number];
}
/** A name with its place in this picture. */
interface Placed {
  shape: Shape;
  name: Name;
  depth: number;
  x: number;
  y: number;
  opacity: number;
  top: Vector;
  isInPicture: boolean;
}

/** The box round something, along the axes of the scene. */
interface Around {
  low: Vector;
  high: Vector;
}
/** While something moves, no more pairs of a name and a body than this are looked at in one picture. */
const MOST_PAIRS = 60_000;

const isPartOf = (shape: Shape, whole: Shape): boolean => shape === whole || (shape.parent !== null && isPartOf(shape.parent, whole));

/** A group has no body of its own. Its name stands over all its parts. */
function partsOf(shapes: Iterable<Shape>): Map<Shape, Around> {
  const boxes = new Map<Shape, Around>();
  for (const shape of shapes) {
    if (!isShown(shape)) continue;
    let own: Around | null = null;
    for (let group = shape.parent; group; group = group.parent) {
      if (!group.label || isDrawn(group)) continue;
      const [middle, reach] = [transform(shape.fullMatrix, middleOf(shape)), reachOf(shape, shape.fullMatrix, halfSizeOf(shape))];
      own ??= { low: mapVector(middle, (value, axis) => value - reach[axis]), high: mapVector(middle, (value, axis) => value + reach[axis]) };
      const { low, high } = boxes.get(group) ?? own;
      const { low: ownLow, high: ownHigh } = own;
      boxes.set(group, { low: mapVector(low, (value, axis) => Math.min(value, ownLow[axis])), high: mapVector(high, (value, axis) => Math.max(value, ownHigh[axis])) });
    }
  }
  return boxes;
}

export interface Labels {
  /** Puts every name where its shape is now. */
  update(isMoving: boolean): void;
  /** Shows what a pointer has found, or nothing. */
  point(shape: Shape | null): void;
}

export function createLabels(stage: Stage, layer: HTMLElement): Labels {
  const { document } = stage.view;
  const names = new Map<Shape, Name>();
  const axes = new Map<Shape, Axis>();
  const title = document.createElement("div");
  title.style.cssText = TITLE_LOOK;
  layer.append(title);
  let pointed: Shape | null = null;
  /** From where all names were last looked at while nothing moved, and which one comes next while something does. */
  let settledView: Matrix | null = null;
  let next = 0;

  const createSign = (text: string): Sign => {
    const element = document.createElement("span");
    element.style.cssText = NAME_LOOK;
    element.textContent = text;
    layer.append(element);
    if (element.offsetWidth > WIDEST_NAME) element.style.cssText += `;max-width:${WIDEST_NAME}px;overflow:hidden;text-overflow:ellipsis`;
    return { element, text, width: element.offsetWidth };
  };
  const onScreen = (place: Vector): [x: number, y: number, depth: number] => {
    const depth = depthOf(stage.projection, place);
    const [x, y] = transform(stage.projection, place);
    return [((x / depth) * 0.5 + 0.5) * stage.width, (0.5 - (y / depth) * 0.5) * stage.height, depth];
  };
  const isInPicture = ([across, down, depth]: readonly [number, number, number]) =>
    depth > 0 && Math.abs(across - stage.width / 2) < stage.width / 2 + OUTSIDE && Math.abs(down - stage.height / 2) < stage.height / 2 + OUTSIDE;
  const point = (shape: Shape | null) => {
    const text = shape ? titleOf(shape) : "";
    const next = text ? shape : null;
    if (next === pointed) return;
    pointed = next;
    title.style.opacity = next ? "1" : "0";
    if (next) title.textContent = text;
    stage.wake();
  };
  const removeOld = () => {
    const isOld = (shape: Shape) => stage.shapes.get(shape.key) !== shape || shape.isGone;
    if (pointed && isOld(pointed)) point(null);
    for (const [shape, { element, text }] of names) {
      if (!isOld(shape) && shape.label === text) continue;
      element.remove();
      names.delete(shape);
    }
    for (const [shape, { signs }] of axes) {
      const isSame = shape.axis?.length === signs.length && signs.every(({ text }, index) => shape.axis?.[index].text === text);
      if (!isOld(shape) && isSame) continue;
      for (const { element } of signs) element.remove();
      axes.delete(shape);
    }
  };

  /** The name stands over the far edge of the top, so that it never lies on its own shape. */
  const placeName = (shape: Shape, parts: Around | undefined): Placed => {
    const name: Name = names.get(shape) ?? { ...createSign(shape.label), isBehind: false, isCovered: false };
    names.set(shape, name);
    const isBody = isDrawn(shape);
    const matrix = parts ? compose(mapVector(parts.low, (value, axis) => (value + parts.high[axis]) / 2), ORIGIN, ONES) : isBody ? shape.fullMatrix : shape.matrix;
    const half: Vector = parts ? mapVector(parts.low, (value, axis) => (parts.high[axis] - value) / 2) : isBody ? halfSizeOf(shape) : [0, 0, 0];
    const [x, y, z] = transform(matrix, isBody ? middleOf(shape) : ORIGIN);
    const away = normalize([x - stage.eye[0], 0, z - stage.eye[2]]);
    const isRound = shape.kind === "sphere" || shape.kind === "text" || shape.kind === "land";
    const depthwise = mapVector([0, 4, 8], (column) => Math.abs(matrix[column] * away[0] + matrix[column + 2] * away[2]));
    const behind = isRound ? 0 : depthwise[0] * half[0] + depthwise[1] * half[1] + depthwise[2] * half[2];
    const up = reachOf(shape, matrix, half)[1];
    const place = onScreen([x + away[0] * behind, y + up, z + away[2] * behind]);
    const [across, down, depth] = place;
    const left = clamp(across, name.width / 2 + 2, stage.width - name.width / 2 - 2);
    const top = Math.max(HIGHEST, down - ABOVE);
    const strength = shape.kind === "text" ? 1 : 0.86;
    return { shape, name, depth, x: left, y: top - HALF_NAME, opacity: strength * clamp((stage.clock - shape.bornAt - 420) / 260), top: [x, y + up, z], isInPicture: isInPicture(place) };
  };

  /** Looks which names a body covers: all of them once the scene rests, and before that a few in each picture. */
  const lookBehind = (placed: Placed[], isMoving: boolean) => {
    const { projection, eye } = stage;
    if (!placed.length || (!isMoving && settledView?.every((value, index) => value === projection[index]))) return;
    const bodies: Body[] = bodiesOf(stage);
    const count = isMoving ? Math.min(placed.length, Math.ceil(MOST_PAIRS / (bodies.length + 1))) : placed.length;
    for (let i = 0; i < count; i += 1) {
      const { shape, name, top } = placed[(next + i) % placed.length];
      name.isBehind = bodies.some((body) => isBetween(body, eye, top) && !isPartOf(body.shape, shape));
    }
    next = (next + count) % placed.length;
    settledView = isMoving ? null : projection;
  };

  /** The nearer thing keeps its name. One behind it gives way before the two touch, and hides where a body covers it. */
  const settleNames = (placed: Placed[], isMoving: boolean) => {
    const taken: Placed[] = [];
    placed.sort((a, b) => (Math.abs(b.depth - a.depth) > 0.01 ? a.depth - b.depth : a.shape.key < b.shape.key ? -1 : 1));
    for (const entry of placed) {
      const { name, x, y, opacity } = entry;
      // One that is hidden needs more room to come back while things move, so it does not flicker.
      const space = name.isCovered && isMoving ? 16 : 6;
      const isTouching = taken.some((other) => Math.abs(other.x - x) < (other.name.width + name.width) / 2 + space && Math.abs(other.y - y) < 13 + space);
      name.isCovered = !entry.isInPicture || isTouching || name.isBehind;
      if (!name.isCovered) taken.push(entry);
      const goal = name.isCovered ? 0 : 1;
      const strength = stage.isStill || name.strength === undefined ? goal : mix(name.strength, goal, name.isCovered ? 0.34 : 0.12);
      const isThere = Math.abs(strength - goal) <= 0.02;
      if (!isThere) stage.wake();
      name.strength = isThere ? goal : strength;
      const { style } = name.element;
      const shown = (opacity * name.strength).toFixed(2);
      if (style.opacity !== shown) style.opacity = shown;
      // One that nobody sees need not follow its shape.
      if (Number(shown)) style.transform = `translate(${x.toFixed(1)}px,${(y + HALF_NAME).toFixed(1)}px) translate(-50%,-100%)`;
    }
  };

  /** The names of rows and columns stand on the two sides that face the viewer. When a side changes they fade over. */
  const chooseSides = (shape: Shape, axis: Axis) => {
    const [x, , z] = transform(invert(shape.matrix), stage.eye);
    [x, z].forEach((value, index) => {
      const facing = value < 0 ? -1 : 1;
      const isChanging = facing !== axis.sides[index];
      const strength = stage.isStill ? 1 : clamp(axis.strengths[index] + (isChanging ? -0.14 : 0.14));
      axis.strengths[index] = strength;
      if (isChanging && (stage.isStill || strength === 0)) axis.sides[index] = facing;
      if (isChanging || strength < 1) stage.wake();
    });
  };

  const placeAxis = (shape: Shape, entries: AxisName[]) => {
    const axis: Axis = axes.get(shape) ?? { signs: entries.map(({ text }) => createSign(text)), sides: [1, 1], strengths: [1, 1] };
    if (!axes.has(shape)) {
      const [x, , z] = transform(invert(shape.matrix), stage.eye);
      axis.sides = [x < 0 ? -1 : 1, z < 0 ? -1 : 1];
      for (const sign of axis.signs) {
        sign.element.style.fontSize = ".75rem";
        sign.width = sign.element.offsetWidth;
      }
      axes.set(shape, axis);
    }
    chooseSides(shape, axis);
    /** The last name that is shown. The next one of its side must not touch it. */
    let last = { x: 0, y: 0, letters: 0, isRow: null as boolean | null };
    for (const [index, { text, place, isRow, isShown }] of entries.entries()) {
      const { element, width } = axis.signs[index];
      const [x, z] = isRow ? [Math.abs(place[0]) * axis.sides[0], place[2]] : [place[0], Math.abs(place[2]) * axis.sides[1]];
      const spot = onScreen(transform(shape.matrix, [x, place[1], z]));
      const [across, down] = spot;
      const [insideX, insideY] = onScreen(transform(shape.matrix, isRow ? [x * 0.9, 0, z] : [x, 0, z * 0.9]));
      const far = Math.hypot(across - insideX, down - insideY) || 1;
      // It hangs on its place by the side that faces the field.
      const [shiftX, shiftY] = [((across - insideX) / far) * 50 - 50, ((down - insideY) / far) * 50 - 50];
      const hang = (shiftX / 100) * width;
      const left = clamp(across + hang, 3, Math.max(3, stage.width - width - 3)) - hang;
      const top = Math.min(down, stage.height - 12);
      element.style.transform = `translate(${left.toFixed(1)}px,${top.toFixed(1)}px) translate(${shiftX.toFixed(0)}%,${shiftY.toFixed(0)}%)`;
      const isCrowded = last.isRow === isRow && Math.abs(down - last.y) < 14 && Math.abs(across - last.x) < (text.length + last.letters) * 3.4 + 4;
      const isVisible = isShown && !isCrowded && isInPicture(spot);
      element.style.opacity = isVisible ? axis.strengths[isRow ? 0 : 1].toFixed(2) : "0";
      if (isVisible) last = { x: across, y: down, letters: text.length, isRow };
    }
  };

  /** Its title, or its name when that is hidden. A part without either is called what it is a part of. */
  const titleOf = (shape: Shape): string => {
    if (shape.title || shape.label) return shape.title || (names.get(shape)?.isCovered && shape.kind !== "text" ? shape.label : "");
    return shape.parent ? titleOf(shape.parent) : "";
  };
  const placeTitle = (shape: Shape) => {
    const matrix = shape.fullMatrix;
    const [across, up, along] = transform(matrix, middleOf(shape));
    const [x, y] = onScreen([across, up + Math.abs(matrix[5]) * halfSizeOf(shape)[1], along]);
    title.style.transform = `translate(${clamp(x, 60, stage.width - 60).toFixed(1)}px,${Math.max(30, y - 8).toFixed(1)}px) translate(-50%,-100%)`;
  };

  return {
    update(isMoving) {
      removeOld();
      const shapes = [...stage.shapes.values()];
      const parts = shapes.some((shape) => shape.kind === "group" && shape.label) ? partsOf(shapes) : null;
      const placed: Placed[] = [];
      for (const shape of shapes) {
        if (shape.isGone) continue;
        if (shape.label) placed.push(placeName(shape, parts?.get(shape)));
        if (shape.axis) placeAxis(shape, shape.axis);
      }
      lookBehind(placed, isMoving);
      settleNames(placed, isMoving);
      if (pointed) placeTitle(pointed);
    },
    point,
  };
}

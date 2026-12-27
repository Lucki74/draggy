import { vectorIn } from "./attributes";
import { LIMITS, notZero } from "./limits";
import { landHeightAt } from "./meshes";
import { animated, animatePlain, type Moment } from "./motion";
import { clamp, compose, easeOut, IDENTITY, invert, mapVector, matrixOf, type Matrix, mixPlacements, moveBy, multiply, ORIGIN, type Placement, quaternionOf, subtract, transform, type Vector } from "./numbers";
import { pipeThrough, springPlaces } from "./pipes";
import type { Shape } from "./shape";
import type { Stage } from "./stage";

/** Where every shape stands: its own place, what it stands in, what it stands on and what it is tied to. */

/** A shape a script changes glides to its new place in this time. */
export const GLIDE = 420;

/** Where its attributes and animations put it in what it stands in, without the glide to a change. */
function placementAt(shape: Shape, moment: Moment): Placement {
  const { motions } = shape;
  const angles = animated(motions, "rotation", shape.rotation, moment);
  const [x, y, z] = animated(motions, "position", shape.position, moment);
  shape.yaw = angles[1];
  return [x, y + shape.lift, z, ...quaternionOf(angles), ...mapVector(animated(motions, "scale", shape.scale, moment), notZero)];
}

function putAt(shape: Shape, placement: Placement): void {
  const { parent, size, shift } = shape;
  const own = matrixOf(placement);
  shape.matrix = parent ? multiply(parent.matrix, own) : own;
  shape.fullMatrix = shift || size.some((value) => value !== 1) ? multiply(shape.matrix, compose(shift ?? ORIGIN, ORIGIN, size)) : shape.matrix;
}

function place(shape: Shape, { clock, motionClock, isStill }: Stage): void {
  shape.isGone = shape.isHidden || Boolean(shape.parent?.isGone);
  const goal = placementAt(shape, motionClock);
  animatePlain(shape, motionClock);

  const since = shape.changedAt === undefined ? Infinity : clock - shape.changedAt;
  if (shape.isDriven || since >= GLIDE || !shape.placement || isStill) {
    shape.placementBefore = null;
    if (since > 150) shape.isDriven = false;
    shape.placement = goal;
  } else shape.placementBefore ??= shape.placement;
  shape.isAtRest = !shape.placementBefore && !shape.motions.length;

  shape.shownPlacement = shape.placementBefore ? mixPlacements(shape.placementBefore, goal, easeOut(since / GLIDE)) : goal;
  putAt(shape, shape.shownPlacement);
}

/** Works a shape out again, unless nothing moves it and nothing moves what it stands in. */
function update(shape: Shape, stage: Stage): void {
  shape.hasMoved = !shape.isAtRest || !shape.placement || Boolean(shape.parent?.hasMoved);
  if (!shape.hasMoved) return;
  stage.areShadowsOld = true;
  place(shape, stage);
}

/** Puts a shape somewhere else at once, without a glide. */
export function moveAtOnce(shape: Shape, stage: Stage, change: Pick<Shape, "rotation"> & Partial<Pick<Shape, "position">>): void {
  Object.assign(shape, change);
  shape.placement = null;
  update(shape, stage);
}

/** Where a shape would be if nothing glided: from here the ground below it is looked for. */
function matrixWithoutGlide(shape: Shape, moment: Moment): Matrix {
  const own = matrixOf(placementAt(shape, moment));
  return shape.parent ? multiply(matrixWithoutGlide(shape.parent, moment), own) : own;
}

/** Five places along the foot in both directions, or only the one below the shape. */
const feet = (width: number): Vector[] =>
  width ? [-1, -0.5, 0, 0.5, 1].flatMap((share): Vector[] => [[share * width, 0, 0], [0, 0, share * width]]) : [ORIGIN];

/** on="#land": a shape stands on the surface below it, whatever its numbers are, and rides on it when it moves. */
export function standOnGround({ shapes }: Stage, moment: Moment): void {
  const all = [...shapes.values()];
  const standing = all.filter((shape) => shape.standsOn);
  if (!standing.length) return;
  const grounds = all.filter((shape) => shape.land).slice(0, LIMITS.grounds);
  for (const shape of standing) {
    const { standsOn = "", footWidth, parent } = shape;
    const around = parent ? matrixWithoutGlide(parent, moment) : IDENTITY;
    const place = transform(around, animated(shape.motions, "position", shape.position, moment));
    let top = -Infinity;
    for (const ground of grounds) {
      const { element, land, shift = ORIGIN } = ground;
      if (!land || !element.matches(standsOn)) continue;
      const matrix = multiply(matrixWithoutGlide(ground, moment), moveBy(shift));
      const inside = invert(matrix);
      for (const foot of feet(footWidth)) {
        const [x, , z] = transform(inside, mapVector(place, (value, axis) => value + foot[axis]));
        if (Math.abs(x) <= land.width / 2 && Math.abs(z) <= land.depth / 2) top = Math.max(top, transform(matrix, [x, landHeightAt(land, x, z), z])[1]);
      }
    }
    // In a group that lies on its side no lift leads upwards.
    const lift = top === -Infinity || Math.abs(around[5]) < 1e-6 ? 0 : (top - around[13]) / around[5];
    if (lift !== shape.lift) shape.isAtRest = false;
    shape.lift = lift;
  }
}

/** "#a 0 1 0": a place, or one seen from a shape. A class counts for copies: the third line goes to the third shape. */
function placeOfEnd(end: string, shape: Shape, { shapes, named }: Stage): Vector | null {
  const [, selector, rest] = end.match(/^\s*([#.][A-Za-z_][\w-]*)?([^]*)$/) ?? [];
  const offset = vectorIn(rest, ORIGIN);
  if (!selector) return offset;
  const matching = named.get(selector) ?? [...shapes.values()].filter(({ element }) => element.matches(selector));
  named.set(selector, matching);
  if (!matching.length) return null;
  return transform(multiply(invert(shape.parent?.matrix ?? IDENTITY), matching[shape.copy % matching.length].matrix), offset);
}

/** Lays a line, a pipe or a spring between its two ends. */
function stretch(shape: Shape, length: number): void {
  if (shape.kind === "line") shape.size = [shape.size[0], length, shape.size[2]];
  else if (!shape.spring || Math.abs(length - (shape.length ?? 0)) > 0.004) {
    shape.length = length;
    const places: Vector[] = shape.spring ? springPlaces(shape.spring, length) : [[0, -length / 2, 0], [0, length / 2, 0]];
    Object.assign(shape, pipeThrough(places, shape.measures[0]));
  }
}

function tieEnds(stage: Stage): void {
  let hasMoved = false;
  for (const shape of stage.shapes.values()) {
    if (!shape.ends) continue;
    const [start, end] = shape.ends.map((text) => placeOfEnd(text, shape, stage));
    const isTied = Boolean(start && end);
    if (isTied !== shape.isTied) stage.areShadowsOld = true;
    shape.isTied = isTied;
    const between = `${start},${end}`;
    if (!start || !end || (!shape.hasMoved && shape.tiedBetween === between)) continue;
    shape.tiedBetween = between;
    hasMoved = true;
    const way = subtract(end, start);
    const length = Math.hypot(...way) || LIMITS.smallest;
    stretch(shape, length);
    moveAtOnce(shape, stage, {
      position: mapVector(start, (value, axis) => (value + end[axis]) / 2),
      rotation: [Math.acos(clamp(way[1] / length, -1, 1)), Math.atan2(way[0], way[2]), 0],
    });
  }
  if (!hasMoved) return;
  // What stands in such a shape comes after it.
  for (const shape of stage.shapes.values()) if (shape.parent?.hasMoved && !shape.ends) update(shape, stage);
}

/** Puts everything where it is at one end of its ways, to be measured there. What is tied already lies between its ends. */
export function poseShapes(stage: Stage, moment: Moment): void {
  standOnGround(stage, moment);
  for (const shape of stage.shapes.values()) if (!shape.isTied) putAt(shape, placementAt(shape, moment));
}

export function placeShapes(stage: Stage): void {
  for (const shape of stage.shapes.values()) update(shape, stage);
  tieEnds(stage);
}


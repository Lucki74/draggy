import { cross, dot, mapVector, type Matrix, normalize, ORIGIN, positionOf, RADIANS, subtract, transform, type Vector } from "./numbers";
import { reachAlong, type RoundAxis, roundAxisOf, type Shape } from "./shape";

/** The room that something needs for a whole turn. It is the same at every moment of it, so the view stands still. */

/** Something solid, measured from its middle. Every direction has the length 1. */
interface Solid {
  middle: Vector;
  /** How far it reaches along a direction. */
  along(way: Vector): number;
  /** How far it reaches away from an axis through its middle. */
  around(axis: Vector): number;
  furthest: number;
  isBall: boolean;
}

const UP: Vector = [0, 1, 0];
const AXES: Vector[] = [[1, 0, 0], UP, [0, 0, 1]];
const lengthOf = (vector: Vector) => Math.hypot(...vector);
const areAlike = (one: Vector, other: Vector) => Math.abs(dot(one, other)) > 0.999;

const ball = (middle: Vector, radius: number): Solid => ({ middle, along: () => radius, around: () => radius, furthest: radius, isBall: true });

function drum(middle: Vector, axis: Vector, radius: number, halfHeight: number): Solid {
  const furthest = Math.hypot(radius, halfHeight);
  return {
    middle,
    along: (way) => Math.abs(dot(axis, way)) * halfHeight + lengthOf(cross(axis, way)) * radius,
    around: (way) => (areAlike(axis, way) ? radius : furthest),
    furthest,
    isBall: false,
  };
}

function solidOf(middle: Vector, matrix: Matrix, half: Vector, round: RoundAxis): Solid {
  const edges = AXES.map((axis, index) => mapVector(transform(matrix, axis, 0), (value) => value * half[index]));
  const lengths = edges.map(lengthOf);
  if (round === "every") return ball(middle, Math.max(...lengths));
  if (round !== null) return drum(middle, normalize(edges[round]), Math.max(...lengths.filter((_, index) => index !== round)), lengths[round]);
  const corners = [[1, 1], [1, -1], [-1, 1], [-1, -1]].map(([up, back]) => mapVector(edges[0], (value, axis) => value + up * edges[1][axis] + back * edges[2][axis]));
  return {
    middle,
    along: (way) => reachAlong(matrix, half, null, way),
    around: (axis) => Math.max(...corners.map((corner) => lengthOf(cross(corner, axis)))),
    furthest: Math.max(...corners.map(lengthOf)),
    isBall: false,
  };
}

/** From this angle on something turns. A pendulum or a boat on the waves only swings, and gets no room for a whole circle. */
const WHOLE_TURN = Math.PI / 2;

/** Notes how far a script has turned a shape so far. */
export function noteTurn(shape: Shape, rotation: Vector): void {
  const [low, high] = shape.turnedBetween ?? [shape.rotation, shape.rotation];
  shape.turnedBetween = [mapVector(low, (value, axis) => Math.min(value, rotation[axis])), mapVector(high, (value, axis) => Math.max(value, rotation[axis]))];
}

/** Which of its three angles goes round. */
function turningAngles({ motions, rotation, turnedBetween }: Shape): number[] {
  if (!motions.length && !turnedBetween) return [];
  const [low, high] = turnedBetween ?? [ORIGIN, ORIGIN];
  return [0, 1, 2].filter((index) => {
    if (high[index] - low[index] >= WHOLE_TURN) return true;
    return motions.some(({ property, from, to, control }) => {
      const [name, axis] = property.split(".");
      if (control || name !== "rotation" || (axis && "xyz"[index] !== axis)) return false;
      const source = axis ? 0 : index;
      return Math.abs(to[source] * RADIANS - (from ? from[source] * RADIANS : rotation[index])) >= WHOLE_TURN;
    });
  });
}

/** The axis one of the angles turns round, in the scene. A shape turns round Z first, then X, then Y. */
function axisOf(shape: Shape, angle: number): Vector {
  if (angle === 2) return normalize(transform(shape.matrix, AXES[2], 0));
  const own: Vector = angle === 1 ? UP : [Math.cos(shape.yaw), 0, -Math.sin(shape.yaw)];
  return normalize(shape.parent ? transform(shape.parent.matrix, own, 0) : own);
}

function turnRound(solid: Solid, center: Vector, axis: Vector): Solid {
  const way = subtract(solid.middle, center);
  if (solid.isBall && lengthOf(way) < 1e-6 * solid.furthest) return solid;
  const height = dot(way, axis);
  return drum(mapVector(center, (value, index) => value + axis[index] * height), axis, lengthOf(cross(way, axis)) + solid.around(axis), solid.along(axis));
}

interface TurningRoom {
  middle: Vector;
  reach: Vector;
  /** How far it reaches from an upright line through its middle. */
  radius: number;
}

/** The room of a shape that turns, or that stands in something that turns. Null when nothing does. */
export function turningRoom(shape: Shape, middle: Vector, matrix: Matrix, half: Vector): TurningRoom | null {
  let solid: Solid | null = null;
  for (let turning: Shape | null = shape; turning; turning = turning.parent) {
    const angles = turningAngles(turning);
    if (!angles.length) continue;
    solid ??= solidOf(middle, matrix, half, roundAxisOf(shape));
    const center = positionOf(turning.matrix);
    solid = angles.length === 1 ? turnRound(solid, center, axisOf(turning, angles[0])) : ball(center, lengthOf(subtract(solid.middle, center)) + solid.furthest);
  }
  if (!solid) return null;
  const { along } = solid;
  return { middle: solid.middle, reach: AXES.map((axis) => along(axis)) as Vector, radius: solid.around(UP) };
}

import { solidityOf } from "./appearance";
import { buildMesh, landHeightAt, NUMBERS_PER_VERTEX } from "./meshes";
import { clamp, dot, invert, mapVector, type Matrix, mix, subtract, transform, type Vector } from "./numbers";
import { halfSizeOf, isShown, middleOf, type Shape } from "./shape";
import type { Stage } from "./stage";

/** What a straight line through the scene meets: the shape under a pointer, or a body in front of a name. */

/** A line from one place to another. Shares of it run from 0 to 1. */
interface Ray {
  from: Vector;
  way: Vector;
}
const along = ({ from, way }: Ray, share: number) => mapVector(from, (value, axis) => value + way[axis] * share);
const seenFrom = (matrix: Matrix, { from, way }: Ray): Ray => ({ from: transform(matrix, from), way: transform(matrix, way, 0) });

/** Where it is inside a box round the origin: from one share to another. */
function throughBox({ from, way }: Ray, half: Vector, last: number): [enter: number, leave: number] {
  let [enter, leave] = [0, last];
  for (let axis = 0; axis < 3; axis += 1) {
    const [one, other] = [(-half[axis] - from[axis]) / way[axis], (half[axis] - from[axis]) / way[axis]];
    enter = Math.max(enter, Math.min(one, other));
    leave = Math.min(leave, Math.max(one, other));
  }
  return [enter, leave];
}

/** Where it meets a ball of the size of a sphere's mesh. */
function meetBall({ from, way }: Ray): number | null {
  const length = dot(way, way);
  const middle = dot(from, way);
  const inside = middle * middle - length * (dot(from, from) - 0.25);
  return inside < 0 ? null : (-middle - Math.sqrt(inside)) / length;
}

/** Where it meets a mesh. So a hole or a missing piece is not touched. */
function meetTriangles({ from: [ox, oy, oz], way: [dx, dy, dz] }: Ray, vertices: Float32Array, triangles: number[]): number | null {
  let nearest: number | null = null;
  for (let i = 0; i < triangles.length; i += 3) {
    const [a, b, c] = [triangles[i] * NUMBERS_PER_VERTEX, triangles[i + 1] * NUMBERS_PER_VERTEX, triangles[i + 2] * NUMBERS_PER_VERTEX];
    const [ax, ay, az] = [vertices[a], vertices[a + 1], vertices[a + 2]];
    const [ux, uy, uz] = [vertices[b] - ax, vertices[b + 1] - ay, vertices[b + 2] - az];
    const [vx, vy, vz] = [vertices[c] - ax, vertices[c + 1] - ay, vertices[c + 2] - az];
    const [px, py, pz] = [dy * vz - dz * vy, dz * vx - dx * vz, dx * vy - dy * vx];
    const volume = ux * px + uy * py + uz * pz;
    if (!volume) continue;
    const [tx, ty, tz] = [ox - ax, oy - ay, oz - az];
    const first = (tx * px + ty * py + tz * pz) / volume;
    if (first < 0 || first > 1) continue;
    const [qx, qy, qz] = [ty * uz - tz * uy, tz * ux - tx * uz, tx * uy - ty * ux];
    const second = (dx * qx + dy * qy + dz * qz) / volume;
    if (second < 0 || first + second > 1) continue;
    const share = (vx * qx + vy * qy + vz * qz) / volume;
    if (share > 0 && share < 1 && (nearest === null || share < nearest)) nearest = share;
  }
  return nearest;
}

const LAND_STEPS = 160;
/** Where it first goes under a surface, between two shares of it. */
function meetLand(ray: Ray, { land }: Shape, enter: number, leave: number): number | null {
  if (!land) return null;
  let before = enter;
  for (let step = 0; step <= LAND_STEPS; step += 1) {
    const share = mix(enter, leave, step / LAND_STEPS);
    const [x, y, z] = along(ray, share);
    if (y <= landHeightAt(land, x, z)) return (before + share) / 2;
    before = share;
  }
  return null;
}

const WITH_BOX = new Set(["box", "plane"]);

export interface Hit {
  shape: Shape;
  place: Vector;
}
export interface Pointing {
  shapeAt(x: number, y: number): Hit | null;
}

export function createPointing(stage: Stage): Pointing {
  const kept = new WeakMap<number[], { detail: number; vertices: Float32Array; triangles: number[] }>();
  const meshOf = (shape: Shape) => {
    const before = kept.get(shape.measures);
    if (before?.detail === stage.detail || !shape.mesh) return before;
    const { vertices, triangles } = buildMesh({ mesh: shape.mesh, measures: shape.measures }, stage.detail);
    const mesh = { detail: stage.detail, vertices: Float32Array.from(vertices), triangles };
    kept.set(shape.measures, mesh);
    return mesh;
  };

  const meet = (shape: Shape, ray: Ray): number | null => {
    const own = seenFrom(invert(shape.fullMatrix), ray);
    if (shape.kind === "sphere") return meetBall(own);
    const [enter, leave] = throughBox({ from: subtract(own.from, middleOf(shape)), way: own.way }, halfSizeOf(shape), 1);
    if (enter >= leave) return null;
    if (shape.kind === "land") return meetLand(own, shape, enter, leave);
    if (shape.mesh && WITH_BOX.has(shape.mesh)) return enter;
    const mesh = meshOf(shape);
    return mesh ? meetTriangles(own, mesh.vertices, mesh.triangles) : null;
  };

  /** The line through a point of the picture, from the near end of the view to the far one. */
  const rayAt = (x: number, y: number): Ray => {
    const back = invert(stage.projection);
    const at = (depth: number) => {
      const [across, up] = [(x / stage.width) * 2 - 1, 1 - (y / stage.height) * 2];
      const weight = back[3] * across + back[7] * up + back[11] * depth + back[15];
      return mapVector(transform(back, [across, up, depth]), (value) => value / weight);
    };
    const from = at(-1);
    return { from, way: subtract(at(1), from) };
  };

  return {
    shapeAt(x, y) {
      const ray = rayAt(x, y);
      const met = [...stage.shapes.values()].flatMap((shape) => {
        const share = isShown(shape) && (shape.veil ?? 1) >= 0.4 ? meet(shape, ray) : null;
        // Along an edge of a box the share is no number.
        return share !== null && share >= 0 && share < 1 ? [{ shape, share }] : [];
      });
      // What one sees through is only named when nothing solid stands behind it.
      const solid = met.filter(({ shape }) => shape.opacity >= 0.4);
      const [hit] = (solid.length ? solid : met).sort((a, b) => a.share - b.share);
      return hit ? { shape: hit.shape, place: along(ray, hit.share) } : null;
    },
  };
}

/** A hollow body hides nothing for certain, so a name behind it stays. */
function isHollow({ mesh, measures }: Shape): boolean {
  switch (mesh) {
    case "torus":
    case "pipe":
    case "dome":
      return true;
    case "tube":
      return Boolean(measures[4]) || Math.abs(measures[3]) < 359;
    case "gear":
      return measures[3] > 0 || measures[4] > 0;
    case "ring":
      return measures[0] > 0;
    default:
      return false;
  }
}

export interface Body {
  shape: Shape;
  /** From the scene into its own measures, once a line has come near it. */
  inside?: Matrix;
  middle: Vector;
  /** It is nowhere further from its middle than this. */
  reach: number;
}
/** Everything that can stand in front of a name. */
export const bodiesOf = (stage: Stage): Body[] =>
  [...stage.shapes.values()]
    .filter((shape) => isShown(shape) && solidityOf(shape, stage) >= 0.4 && stage.clock >= shape.bornAt && !isHollow(shape))
    .map((shape) => {
      const { fullMatrix } = shape;
      const half = halfSizeOf(shape);
      const reach = [0, 1, 2].reduce((sum, axis) => sum + half[axis] * Math.hypot(fullMatrix[axis * 4], fullMatrix[axis * 4 + 1], fullMatrix[axis * 4 + 2]), 0);
      return { shape, middle: transform(fullMatrix, middleOf(shape)), reach };
    });

/** Whether a line passes a body so far away that it cannot meet it. This is asked for every name and every body. */
function passes({ middle: [x, y, z], reach }: Body, [eyeX, eyeY, eyeZ]: Vector, [toX, toY, toZ]: Vector): boolean {
  const [wayX, wayY, wayZ] = [toX - eyeX, toY - eyeY, toZ - eyeZ];
  const share = clamp(((x - eyeX) * wayX + (y - eyeY) * wayY + (z - eyeZ) * wayZ) / (wayX * wayX + wayY * wayY + wayZ * wayZ));
  return (eyeX + wayX * share - x) ** 2 + (eyeY + wayY * share - y) ** 2 + (eyeZ + wayZ * share - z) ** 2 > reach * reach;
}

/** A name stands right at its shape. What lies this near to it does not cover it. */
const JUST_BEFORE = 0.985;
const ROUND_AS_BOX = 0.85;

export function isBetween(body: Body, eye: Vector, place: Vector): boolean {
  if (passes(body, eye, place)) return false;
  const { shape } = body;
  const inside = (body.inside ??= invert(shape.fullMatrix));
  const from = transform(inside, eye);
  const ray: Ray = { from, way: subtract(transform(inside, place), from) };
  if (shape.kind === "sphere") {
    const share = meetBall(ray);
    return share !== null && dot(ray.from, ray.way) < 0 && share < JUST_BEFORE;
  }
  if (shape.land) {
    const { land } = shape;
    return Array.from({ length: 23 }, (_, step) => along(ray, (step + 1) / 25)).some(
      ([x, y, z]) => Math.abs(x) < land.width / 2 && Math.abs(z) < land.depth / 2 && y > -0.1 && y < landHeightAt(land, x, z),
    );
  }
  const [width, height, depth] = halfSizeOf(shape);
  const round = shape.mesh === "tube" || shape.mesh === "gear" || shape.mesh === "ring" ? ROUND_AS_BOX : 1;
  // A tube stands along its height, a wheel along its depth.
  const half: Vector = shape.mesh === "tube" ? [width * round, height, depth * round] : [width * round, height * round, depth];
  const [enter, leave] = throughBox(ray, half, JUST_BEFORE);
  return enter < leave;
}

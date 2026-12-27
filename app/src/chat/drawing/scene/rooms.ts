import type { Land } from "./meshes";
import { mapVector, mix, ORIGIN, positionOf, transform, type Vector } from "./numbers";
import { moveAtOnce, placeShapes, poseShapes, standOnGround } from "./placing";
import { halfSizeOf, isDrawn, middleOf, reachOf, type Shape } from "./shape";
import type { Stage } from "./stage";
import { turningRoom } from "./turning";

/** How much room the scene takes, and what counts for it: the view shows all of it and nothing is cut off. */

interface Bounds {
  low: Vector;
  high: Vector;
}
/** A round slice of a shape's own room. */
interface Disc {
  x: number;
  z: number;
  radius: number;
  middle: number;
  halfHeight: number;
}
interface Taken extends Bounds {
  shape: Shape;
  discs: Disc[];
}

const FAR = 9e9;
const boundsOf = (list: Bounds[]): Bounds => ({
  low: mapVector([0, 1, 2], (axis) => Math.min(FAR, ...list.map(({ low }) => low[axis]))),
  high: mapVector([0, 1, 2], (axis) => Math.max(-FAR, ...list.map(({ high }) => high[axis]))),
});
const lengthOf = ({ low, high }: Bounds, axis: number) => high[axis] - low[axis];
const widthOf = (bounds: Bounds) => Math.hypot(lengthOf(bounds, 0), lengthOf(bounds, 2));
const sizeOf = (list: Bounds[]) => {
  const bounds = boundsOf(list);
  return Math.hypot(widthOf(bounds), lengthOf(bounds, 1));
};

/** How high a surface is at most in rings round its middle: seen from any side it is never outside that. */
function landDiscs(shape: Shape, land: Land, fullDepth: number): Disc[] {
  const RINGS = 6;
  const { rows, width, height, depth, low, high, base } = land;
  const scale = mapVector([0, 4, 8], (column) => Math.hypot(shape.fullMatrix[column], shape.fullMatrix[column + 1], shape.fullMatrix[column + 2]));
  const [x, y, z] = positionOf(shape.matrix);
  const radius = Math.hypot(width * scale[0], fullDepth * scale[2]) / 2;
  const disc = (top: number, share: number): Disc => ({ x, z, radius: radius * share, middle: y + ((top - base) / 2) * scale[1], halfHeight: ((top + base) / 2) * scale[1] });
  // While its rows still come, it gets the room of the whole.
  if (depth < fullDepth - 1e-6) return [disc(height, 1)];
  const tops = Array<number>(RINGS + 1).fill(-base);
  rows.forEach((row, rowIndex) =>
    row.forEach((value, column) => {
      const away = Math.hypot((column / (row.length - 1) - 0.5) * width * scale[0], (rowIndex / (rows.length - 1) - 0.5) * depth * scale[2]);
      const ring = Math.ceil((away / radius) * RINGS - 1e-6);
      tops[ring] = Math.max(tops[ring], ((value - low) / (high - low || 1)) * height);
    }),
  );
  return tops.map((top, ring) => disc(top, ring / RINGS));
}

/** The half size of what it draws. A name needs no room of its own, only its place. */
function halfRoomOf(shape: Shape): Vector {
  if (shape.kind === "text") return ORIGIN;
  return shape.kind === "bars" && shape.field ? mapVector(shape.field.size, (value) => value / 2) : halfSizeOf(shape);
}

function roomOf(shape: Shape): Taken {
  const { kind, field, land } = shape;
  const isField = kind === "bars" || kind === "land";
  const half = halfRoomOf(shape);
  const matrix = isField || kind === "text" ? shape.matrix : shape.fullMatrix;
  const middle = transform(matrix, kind === "bars" ? [0, half[1], 0] : middleOf(shape));
  const turning = turningRoom(shape, middle, matrix, half);
  const { middle: center, reach } = turning ?? { middle, reach: reachOf(shape, matrix, half) };
  shape.isFlat = reach[1] < 0.06 * Math.min(reach[0], reach[2]);
  const radius = turning?.radius ?? (kind === "sphere" ? reach[0] : Math.hypot(reach[0], reach[2]));
  const isStillLand = land && field && !turning;
  return {
    shape,
    low: mapVector(center, (value, axis) => value - reach[axis]),
    high: mapVector(center, (value, axis) => value + reach[axis]),
    discs: isStillLand ? landDiscs(shape, land, field.size[2]) : [{ x: center[0], z: center[2], radius, middle: center[1], halfHeight: reach[1] }],
  };
}

const isNamed = ({ shape }: Taken) => Boolean(shape.label || shape.title);
/** The one that lies furthest away, by the given distance. */
const furthest = (rooms: Taken[], distance: (room: Taken) => number) => rooms.reduce((far, room) => (distance(room) > distance(far) ? room : far));

/** A ground lies under all the rest and is much wider. The view would show it and leave the rest tiny, named or not. */
function withoutGround(rooms: Taken[]): Taken[] {
  const isLow = (room: Taken) => room.shape.isFlat;
  const standing = rooms.filter((room) => !isLow(room));
  for (const { shape } of rooms) shape.isGround = false;
  if (!standing.length) return rooms;
  const all = boundsOf(standing);
  const width = widthOf(all);
  return rooms.filter((room) => {
    if (!isLow(room)) return true;
    const isUnder = room.high[1] < mix(all.low[1], all.high[1], 0.3) && [0, 2].every((axis) => room.low[axis] < all.low[axis] + 0.1 * width && room.high[axis] > all.high[axis] - 0.1 * width);
    room.shape.isGround = isUnder && widthOf(room) > 2.2 * Math.max(width, lengthOf(all, 1));
    return !room.shape.isGround;
  });
}

/** One small thing forgotten far away does not count. Of two, nobody can say which one that is. */
function withoutStray(rooms: Taken[]): Taken[] {
  if (rooms.length <= 2) return rooms;
  const middle = mapVector([0, 1, 2], (axis) => {
    const doubled = rooms.map(({ low, high }) => low[axis] + high[axis]).sort((a, b) => a - b);
    return doubled[Math.floor(doubled.length / 2)] / 2;
  });
  const last = furthest(rooms, ({ low, high }) => Math.hypot(...mapVector(middle, (value, axis) => (low[axis] + high[axis]) / 2 - value)));
  const rest = rooms.filter((room) => room !== last);
  const isStray = !isNamed(last) && sizeOf([last]) < 0.05 * sizeOf(rooms) && sizeOf(rest) < sizeOf(rooms) / 4;
  return isStray ? rest : rooms;
}

/** One absurd position or size must not make everything else vanish. */
function withoutAbsurd(rooms: Taken[]): Taken[] {
  let kept = rooms;
  for (let i = 0; i < 8 && kept.length > 1; i += 1) {
    const last = furthest(kept, ({ low, high }) => Math.max(...low.map(Math.abs), ...high.map(Math.abs)));
    const rest = kept.filter((room) => room !== last);
    if (sizeOf(rest) * 40 > sizeOf(kept)) break;
    kept = rest;
  }
  return kept;
}

/** The walls of a closed room: thin, upright, nearly as tall as the scene, as long as half of it, and at its edge. */
function findWalls(rooms: Taken[]): void {
  const all = boundsOf(rooms);
  const [width, tall, deep] = mapVector([0, 1, 2], (axis) => lengthOf(all, axis));
  const offCenter = (room: Taken, axis: number) => room.low[axis] + room.high[axis] - all.low[axis] - all.high[axis];
  const walls = rooms.filter((room) => {
    room.shape.outward = null;
    if (room.shape.kind !== "box") return false;
    const [across, along] = [lengthOf(room, 0), lengthOf(room, 2)];
    const long = Math.max(across, along);
    const isWall = lengthOf(room, 1) > 0.6 * tall && Math.min(across, along) < 0.1 * long && long > 0.45 * Math.max(width, deep);
    return isWall && Math.max(Math.abs(offCenter(room, 0)) / width, Math.abs(offCenter(room, 2)) / deep) > 0.7;
  });
  if (walls.length < 3) return;
  for (const room of walls) {
    const isAcross = lengthOf(room, 0) < lengthOf(room, 2);
    room.shape.outward = isAcross ? [Math.sign(offCenter(room, 0)), 0, 0] : [0, 0, Math.sign(offCenter(room, 2))];
  }
  // Its ceiling is in the way from above.
  for (const room of rooms) {
    const { shape, low } = room;
    if (shape.isFlat && shape.kind === "box" && low[1] > all.low[1] + 0.7 * tall && widthOf(room) > 0.8 * widthOf(all)) shape.outward = [0, 1, 0];
  }
}

/** Written without a turn at the height of the floor, a plane is meant as the floor. */
function layPlanes(shown: Shape[], stage: Stage): void {
  const planes = shown.filter((shape) => shape.mayLie);
  if (!planes.length) return;
  const others = boundsOf(shown.filter((shape) => !shape.mayLie).map(roomOf));
  const pitch = others.low[1] > -0.02 && others.high[1] > 0 ? -Math.PI / 2 : 0;
  for (const plane of planes) {
    if (plane.rotation[0] === pitch) continue;
    moveAtOnce(plane, stage, { rotation: [pitch, 0, 0] });
    // What stands on it follows with the next picture.
    plane.isAtRest = false;
  }
}

/** Hidden things keep their room, so the view stays when they are switched. Unless the rest would stand small in a corner. */
function withHidden(rooms: Taken[]): Taken[] {
  const visible = rooms.filter(({ shape }) => !shape.isGone);
  return visible.length && sizeOf(visible) < 0.6 * sizeOf(rooms) ? visible : rooms;
}

/** From where everything starts to where it goes. So the view shows the whole way and stands still on it. */
function roomsOnTheWay(stage: Stage, shown: Shape[]): Taken[] {
  const { isStill, motionClock, shapes } = stage;
  const isMoving = !isStill && [...shapes.values()].some(({ motions }) => motions.some(({ control }) => !control));
  const [rooms, later] = (isMoving ? (["start", "goal"] as const) : [motionClock]).map((moment) => {
    poseShapes(stage, moment);
    return shown.map(roomOf);
  });
  standOnGround(stage, motionClock);
  placeShapes(stage);
  if (!later) return rooms;
  return rooms.map((room, index) => {
    const goal = later[index];
    const areAlike = roundedText(room) === roundedText(goal);
    return { ...room, ...boundsOf([room, goal]), discs: areAlike ? room.discs : [...room.discs, ...goal.discs] };
  });
}

const hasRoom = (shape: Shape) => (isDrawn(shape) || shape.kind === "bars" || (shape.kind === "text" && shape.label !== "")) && shape.countsForView;
const roundedText = ({ low, high }: Bounds) => [...low, ...high].map((value) => value.toFixed(2)).join();

/** Puts every shape in its place and finds the room of the whole. */
export function measureRoom(stage: Stage): void {
  standOnGround(stage, stage.motionClock);
  placeShapes(stage);
  const shown = [...stage.shapes.values()].filter(hasRoom);
  if (!shown.some((shape) => shape.kind !== "text")) return;
  layPlanes(shown, stage);
  const rooms = withoutAbsurd(withoutStray(withoutGround(withHidden(roomsOnTheWay(stage, shown)))));
  findWalls(rooms);

  const bounds = boundsOf(rooms);
  const { low, high } = bounds;
  const center = mapVector(low, (value, axis) => (value + high[axis]) / 2);
  const radius = Math.max(0.9, Math.hypot(...mapVector(low, (value, axis) => (high[axis] - value) / 2)));
  const standsOnFloor = low[1] > -0.02;
  const { room } = stage;
  const written = roundedText(bounds);
  stage.room = {
    center,
    radius,
    standsOnFloor,
    floor: standsOnFloor ? 0 : low[1] - radius * 0.12,
    slices: rooms.flatMap(({ discs }) => discs).map((disc) => [Math.hypot(disc.x - center[0], disc.z - center[2]) + disc.radius, disc.middle - center[1], disc.halfHeight]),
    size: written,
    changedAt: written === room.size ? room.changedAt : stage.clock,
  };
}

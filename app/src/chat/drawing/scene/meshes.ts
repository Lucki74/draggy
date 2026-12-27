import { LIMITS } from "./limits";
import { clamp, cross, dot, mapVector, mix, normalize, RADIANS, subtract, throughPoints, type Vector } from "./numbers";

/** Triangles, with a direction for the light and a net whose whole numbers are the lines one sees first. */
export interface Mesh {
  /** Eight numbers for each corner: its place, its direction and where it lies in the net. */
  vertices: number[];
  /** Three corners for each triangle. */
  triangles: number[];
}
export const NUMBERS_PER_VERTEX = 8;

/** A surface over rows of numbers. */
export interface Land {
  rows: number[][];
  width: number;
  height: number;
  depth: number;
  low: number;
  high: number;
  /** How far its sides go down to a flat bottom. */
  base: number;
}

export type MeshKind = "box" | "dome" | "gear" | "land" | "pipe" | "plane" | "ring" | "sphere" | "torus" | "tube";
/** What a mesh is built from. `detail` is 1, or less when a scene has very many round shapes. */
export interface MeshSource {
  mesh: MeshKind;
  measures: number[];
  land?: Land;
}

const { PI, cos, sin, min, max } = Math;
/** Smaller fields of numbers are rounded between the numbers. Larger ones run straight. */
const MOST_ROUNDED_CELLS = 900;

type Point = (across: number, along: number) => [place: Vector, direction: Vector];

/** A sheet of squares, bent by `point`. The net has its own number of lines. */
function sheet(columns: number, rows: number, point: Point, netColumns = columns, netRows = rows): Mesh {
  const mesh: Mesh = { vertices: [], triangles: [] };
  for (let row = 0; row <= rows; row += 1) {
    for (let column = 0; column <= columns; column += 1) {
      const [place, direction] = point(column / columns, row / rows);
      mesh.vertices.push(...place, ...direction, (column / columns) * netColumns, (row / rows) * netRows);
    }
  }
  for (let row = 0; row < rows; row += 1) {
    for (let column = 0; column < columns; column += 1) {
      const corner = row * (columns + 1) + column;
      const below = corner + columns + 1;
      mesh.triangles.push(corner, corner + 1, below, corner + 1, below + 1, below);
    }
  }
  return mesh;
}

function join(...parts: Mesh[]): Mesh {
  const whole: Mesh = { vertices: [], triangles: [] };
  for (const { vertices, triangles } of parts) {
    const first = whole.vertices.length / NUMBERS_PER_VERTEX;
    // Not spread into one call: a large surface has more numbers than a call may have arguments.
    for (const value of vertices) whole.vertices.push(value);
    for (const corner of triangles) whole.triangles.push(first + corner);
  }
  return whole;
}

const box = (): Mesh => {
  const sides: Vector[] = [[0, 0, 1], [0, 0, -1], [1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0]];
  return join(
    ...sides.map((side) => {
      const first: Vector = side[1] ? [1, 0, 0] : [0, 1, 0];
      const second = cross(side, first);
      return sheet(1, 1, (across, along) => [mapVector(side, (value, axis) => value / 2 + first[axis] * (across - 0.5) + second[axis] * (along - 0.5)), side]);
    }),
  );
};

const plane = () => sheet(1, 1, (across, along) => [[across - 0.5, along - 0.5, 0], [0, 0, 1]]);

const sphere = (cut: (count: number) => number) =>
  sheet(
    cut(48),
    cut(28),
    (across, along) => {
      const direction: Vector = [sin(along * PI) * cos(across * 2 * PI), cos(along * PI), sin(along * PI) * sin(across * 2 * PI)];
      return [mapVector(direction, (value) => value / 2), direction];
    },
    12,
    8,
  );

/** The part of a ball that A-Frame's phi and theta leave: an open shell. */
const dome = (cut: (count: number) => number, [from, arc, top, down]: number[]) =>
  sheet(
    cut(48),
    cut(28),
    (across, along) => {
      const round = (from + across * arc) * RADIANS;
      const below = (top + along * down) * RADIANS;
      const direction: Vector = [-cos(round) * sin(below), cos(below), sin(round) * sin(below)];
      return [mapVector(direction, (value) => value / 2), direction];
    },
    12,
    8,
  );

/** A cylinder, a cone, or a slice of one. */
const tube = (cut: (count: number) => number, [top, bottom, from = 0, arc = 360, isOpen = 0]: number[]) => {
  const lid = (radius: number, y: number, up: number) =>
    sheet(
      cut(48),
      1,
      (across, along) => {
        const [angle, out] = [(from + across * arc) * RADIANS, mix(0, radius, along)];
        return [[cos(angle) * out, y, sin(angle) * out], [0, up, 0]];
      },
      0.5,
      1,
    );
  const side = sheet(
    cut(48),
    1,
    (across, along) => {
      const [angle, out] = [(from + across * arc) * RADIANS, mix(top, bottom, along)];
      return [[cos(angle) * out, 0.5 - along, sin(angle) * out], normalize([cos(angle), bottom - top, sin(angle)])];
    },
    8,
    1,
  );
  return isOpen ? side : join(side, lid(top, 0.5, 1), lid(bottom, -0.5, -1));
};

const torus = (cut: (count: number) => number, [radius, tubeRadius, arc]: number[]) => {
  const isWire = tubeRadius / radius < 0.05;
  return sheet(
    cut(72),
    cut(12),
    (across, along) => {
      const [round, turn] = [across * arc * RADIANS, along * 2 * PI];
      const direction: Vector = [cos(round) * cos(turn), sin(round) * cos(turn), sin(turn)];
      return [[cos(round) * radius + direction[0] * tubeRadius, sin(round) * radius + direction[1] * tubeRadius, direction[2] * tubeRadius], direction];
    },
    isWire ? 0.5 : 16,
    isWire ? 0.5 : 4,
  );
};

const ring = (cut: (count: number) => number, [inside, outside]: number[]) =>
  sheet(
    cut(72),
    1,
    (across, along) => {
      const [angle, out] = [across * 2 * PI, mix(inside, outside, along)];
      return [[cos(angle) * out, sin(angle) * out, 0], [0, 0, 1]];
    },
    0.5,
    1,
  );

/** A wheel with teeth, its middle along z. With a rim the teeth point inwards. Tooth 0 stands at 3 o'clock. */
function gear([teeth, radius, depth, hole, rim]: number[]): Mesh {
  const mesh: Mesh = { vertices: [], triangles: [] };
  const [tooth, half] = [(2 * radius) / teeth, depth / 2];
  type Flat = [number, number];
  const at = (angle: number, out: number): Flat => [cos(angle) * out, sin(angle) * out];
  const outline: { angle: number; out: number }[] = [];
  for (let index = 0; index < teeth; index += 1) {
    for (const [share, isTip] of [[-0.36, false], [-0.13, true], [0.13, true], [0.36, false]] as const) {
      const inwards = isTip ? -0.9 : 1.1;
      outline.push({ angle: ((index + share) / teeth) * 2 * PI, out: radius + tooth * (rim ? inwards : -inwards) });
    }
  }
  const NET_OF_EDGE: Flat[] = [[0, 0], [1, 0], [1, 1], [0, 1]];
  const NET_OF_FACE: Flat[] = [[0.5, 0], [0.5, 0], [0.5, 1], [0.5, 1]];
  const square = (corners: Vector[], direction: Vector, net: Flat[]) => {
    const first = mesh.vertices.length / NUMBERS_PER_VERTEX;
    corners.forEach((corner, index) => mesh.vertices.push(...corner, ...direction, ...net[index]));
    mesh.triangles.push(first, first + 1, first + 2, first, first + 2, first + 3);
  };
  outline.forEach(({ angle, out }, index) => {
    const following = outline[(index + 1) % outline.length];
    const nextAngle = following.angle < angle ? following.angle + 2 * PI : following.angle;
    const [here, next] = [at(angle, out), at(nextAngle, following.out)];
    const side = mapVector(normalize([next[1] - here[1], here[0] - next[0], 0]), (value) => (rim ? -value : value));
    square([[...here, half], [...next, half], [...next, -half], [...here, -half]], side, NET_OF_EDGE);
    const [inner, innerNext] = [at(angle, rim || hole), at(nextAngle, rim || hole)];
    for (const z of [half, -half]) square([[...here, z], [...next, z], [...innerNext, z], [...inner, z]], [0, 0, Math.sign(z)], NET_OF_FACE);
    if (rim || hole) {
      const outwards = rim ? 1 : -1;
      const direction = normalize([(inner[0] + innerNext[0]) * outwards, (inner[1] + innerNext[1]) * outwards, 0]);
      square([[...inner, half], [...innerNext, half], [...innerNext, -half], [...inner, -half]], direction, NET_OF_FACE);
    }
  });
  return mesh;
}

/** A round pipe through a list of places, closed at both ends. */
function pipe(cut: (count: number) => number, [radius, ...numbers]: number[]): Mesh {
  const places: Vector[] = [];
  for (let index = 0; index < numbers.length; index += 3) places.push([numbers[index], numbers[index + 1], numbers[index + 2]]);
  const last = places.length - 1;
  const ways = places.map((_, index) => normalize(subtract(places[min(last, index + 1)], places[max(0, index - 1)])));
  // The side is carried along from place to place, or the pipe would twist where it goes straight up.
  let side = normalize(cross(ways[0], Math.abs(ways[0][1]) > 0.9 ? [1, 0, 0] : [0, 1, 0]));
  const frames = ways.map((way) => {
    const leaning = dot(side, way);
    side = normalize(mapVector(side, (value, axis) => value - way[axis] * leaning));
    return { side, up: cross(way, side) };
  });
  const rings = [
    { index: 0, size: 0, end: -1 },
    { index: 0, size: 1, end: -1 },
    ...places.map((_, index) => ({ index, size: 1, end: 0 })),
    { index: last, size: 1, end: 1 },
    { index: last, size: 0, end: 1 },
  ];
  return sheet(
    cut(10),
    rings.length - 1,
    (across, along) => {
      const { index, size, end } = rings[Math.round(along * (rings.length - 1))];
      const angle = -across * 2 * PI;
      const frame = frames[index];
      const out = mapVector(frame.side, (value, axis) => value * cos(angle) + frame.up[axis] * sin(angle));
      return [mapVector(places[index], (value, axis) => value + out[axis] * radius * size), end ? mapVector(ways[index], (value) => value * end) : out];
    },
    1,
    min(40, last),
  );
}

/** How high a surface is at a place counted in its columns and rows. */
export function heightAt({ rows, height, low, high }: Land, column: number, row: number): number {
  const [lastRow, lastColumn] = [rows.length - 1, rows[0].length - 1];
  const [firstColumn, firstRow] = [min(lastColumn - 1, Math.trunc(column)), min(lastRow - 1, Math.trunc(row))];
  const isStraight = lastColumn * lastRow > MOST_ROUNDED_CELLS;
  const number = (x: number, z: number) => rows[clamp(z, 0, lastRow)][clamp(x, 0, lastColumn)] ?? low;
  const between = (before: number, from: number, to: number, after: number, share: number) =>
    isStraight ? mix(from, to, share) : throughPoints(before, from, to, after, share);
  const alongRow = (z: number) =>
    between(number(firstColumn - 1, z), number(firstColumn, z), number(firstColumn + 1, z), number(firstColumn + 2, z), column - firstColumn);
  const value = between(alongRow(firstRow - 1), alongRow(firstRow), alongRow(firstRow + 1), alongRow(firstRow + 2), row - firstRow);
  return ((value - low) / (high - low || 1)) * height;
}

/** How high a surface is at a place of its own space. */
export const landHeightAt = (land: Land, x: number, z: number) =>
  heightAt(land, clamp(x / land.width + 0.5) * (land.rows[0].length - 1), clamp(z / land.depth + 0.5) * (land.rows.length - 1));

/** A small surface is cut finer than its numbers, as it is rounded between them. */
function gridOf({ rows }: Land) {
  const [cellsDeep, cellsWide] = [rows.length - 1, max(...rows.map((row) => row.length)) - 1];
  return { cellsDeep, cellsWide, steps: cellsWide * cellsDeep <= MOST_ROUNDED_CELLS ? 3 : 1 };
}

function landMesh(land: Land): Mesh {
  const { width, depth, base } = land;
  const { cellsDeep, cellsWide, steps } = gridOf(land);
  const [columns, lines] = [cellsWide * steps, cellsDeep * steps];
  const heights = Array.from({ length: lines + 1 }, (_, line) =>
    Float32Array.from({ length: columns + 1 }, (_, column) => heightAt(land, column / steps, line / steps)),
  );
  const top = sheet(
    columns,
    lines,
    (across, along) => {
      const [column, line] = [Math.round(across * columns), Math.round(along * lines)];
      const [left, right, back, front] = [max(0, column - 1), min(columns, column + 1), max(0, line - 1), min(lines, line + 1)];
      const slopeX = ((heights[line][left] - heights[line][right]) * columns) / width / (right - left);
      const slopeZ = ((heights[back][column] - heights[front][column]) * lines) / depth / (front - back);
      return [[(across - 0.5) * width, heights[line][column], (along - 0.5) * depth], normalize([slopeX, 1, slopeZ])];
    },
    cellsWide,
    cellsDeep,
  );
  if (!base) return top;

  // Sides down to a flat bottom make it a piece of land that stands on the table.
  const side = (count: number, edge: (share: number) => Vector, direction: Vector, row: (share: number) => number): Mesh => {
    const wall = sheet(
      count,
      1,
      (across, along) => {
        const [x, y, z] = edge(across);
        return [[x, along ? -base : y, z], direction];
      },
      0.5,
      0.5,
    );
    // Its net counts rows like the top, so that both rise together.
    const vertices = wall.vertices.map((value, index) => (index % 8 === 7 ? row((Math.floor(index / 8) % (count + 1)) / count) : value));
    return { ...wall, vertices };
  };
  const x = (share: number) => (share - 0.5) * width;
  const z = (share: number) => (share - 0.5) * depth;
  const column = (share: number) => Math.round(share * columns);
  const line = (share: number) => Math.round(share * lines);
  return join(
    top,
    side(columns, (share) => [x(share), heights[0][column(share)], -depth / 2], [0, 0, -1], () => 0),
    side(columns, (share) => [x(share), heights[lines][column(share)], depth / 2], [0, 0, 1], () => cellsDeep),
    side(lines, (share) => [-width / 2, heights[line(share)][0], z(share)], [-1, 0, 0], (share) => share * cellsDeep),
    side(lines, (share) => [width / 2, heights[line(share)][columns], z(share)], [1, 0, 0], (share) => share * cellsDeep),
  );
}

/** Its top, and the four sides if it has a base. */
function landTriangles(land: Land): number {
  const { cellsWide, cellsDeep, steps } = gridOf(land);
  return 2 * steps * (cellsWide * cellsDeep * steps + (land.base ? 2 * (cellsWide + cellsDeep) : 0));
}

/** Into how many parts something round is cut. Fewer than six, and it is not round any more. */
const cutAt = (detail: number) => (count: number) => max(6, Math.round(count * detail));

export function buildMesh({ mesh, measures, land }: MeshSource, detail: number): Mesh {
  const cut = cutAt(detail);
  switch (mesh) {
    case "box":
      return box();
    case "plane":
      return plane();
    case "sphere":
      return sphere(cut);
    case "dome":
      return dome(cut, measures);
    case "tube":
      return tube(cut, measures);
    case "torus":
      return torus(cut, measures);
    case "ring":
      return ring(cut, measures);
    case "gear":
      return gear(measures);
    case "pipe":
      return pipe(cut, measures);
    case "land":
      return land ? landMesh(land) : { vertices: [], triangles: [] };
  }
}

/** A flat square with many corners, for a ground that is drawn point by point. */
export const groundMesh = () => sheet(24, 24, (across, along) => [[across - 0.5, 0, along - 0.5], [0, 1, 0]]);

/** How many triangles a mesh has. */
export function triangleCount({ mesh, measures, land }: MeshSource, detail: number): number {
  const cut = cutAt(detail);
  switch (mesh) {
    case "box":
      return 12;
    case "plane":
      return 2;
    case "sphere":
    case "dome":
      return 2 * cut(48) * cut(28);
    case "torus":
      return 2 * cut(72) * cut(12);
    case "tube":
      return 2 * cut(48) * (measures[4] ? 1 : 3);
    case "ring":
      return 2 * cut(72);
    case "pipe":
      return 2 * cut(10) * ((measures.length - 1) / 3 + 3);
    case "gear":
      return measures[0] * (measures[3] || measures[4] ? 32 : 24);
    case "land":
      return land ? landTriangles(land) : 0;
  }
}

export const LEAST_DETAIL = 0.25;
/** Fully round, until a scene has so many round shapes that a picture would take too long. */
export const detailFor = (sources: MeshSource[]) =>
  [1, 0.7, 0.5, 0.35].find((detail) => sources.reduce((sum, source) => sum + triangleCount(source, detail), 0) <= LIMITS.triangles) ?? LEAST_DETAIL;

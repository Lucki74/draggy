export type Vector = [number, number, number];
/** Four by four, column after column, as the graphics card reads it. */
export type Matrix = Float32Array;
/** Where a shape stands: its position, its turn as a quaternion and its scale, in ten numbers that can be mixed. */
export type Placement = number[];

export const RADIANS = Math.PI / 180;
export const ORIGIN: Vector = [0, 0, 0];
export const ONES: Vector = [1, 1, 1];

export const clamp = (value: number, low = 0, high = 1) => Math.min(high, Math.max(low, value));
export const mix = (from: number, to: number, share: number) => from + (to - from) * share;
/** Fast at first, then slower and slower. */
export const easeOut = (share: number) => 1 - (1 - clamp(share)) ** 3;
export const smoothStep = (share: number) => share * share * (3 - 2 * share);

export const mapVector = (vector: ArrayLike<number>, change: (value: number, axis: number) => number): Vector => [change(vector[0], 0), change(vector[1], 1), change(vector[2], 2)];
export const subtract = (from: ArrayLike<number>, amount: ArrayLike<number>) => mapVector(from, (value, axis) => value - amount[axis]);
export const dot = (one: ArrayLike<number>, other: ArrayLike<number>) => one[0] * other[0] + one[1] * other[1] + one[2] * other[2];
export const cross = (one: Vector, other: Vector): Vector => [
  one[1] * other[2] - one[2] * other[1],
  one[2] * other[0] - one[0] * other[2],
  one[0] * other[1] - one[1] * other[0],
];
export const mixVectors = (from: Vector, to: Vector, share: number) => mapVector(from, (value, axis) => mix(value, to[axis], share));

export function normalize(vector: Vector): Vector {
  const length = Math.hypot(...vector) || 1;
  return mapVector(vector, (value) => value / length);
}

export function multiply(left: Matrix, right: Matrix): Matrix {
  const product = new Float32Array(16);
  for (let column = 0; column < 16; column += 4) {
    for (let row = 0; row < 4; row += 1) {
      product[column + row] = left[row] * right[column] + left[row + 4] * right[column + 1] + left[row + 8] * right[column + 2] + left[row + 12] * right[column + 3];
    }
  }
  return product;
}

/** Scales, then turns round Z, X and Y as A-Frame does, then moves. The turn is in radians. */
export function compose([x, y, z]: Vector, [pitch, yaw, roll]: Vector, [width, height, depth]: Vector): Matrix {
  const [cosPitch, sinPitch, cosYaw, sinYaw, cosRoll, sinRoll] = [Math.cos(pitch), Math.sin(pitch), Math.cos(yaw), Math.sin(yaw), Math.cos(roll), Math.sin(roll)];
  return new Float32Array([
    (cosYaw * cosRoll + sinYaw * sinPitch * sinRoll) * width,
    cosPitch * sinRoll * width,
    (cosYaw * sinPitch * sinRoll - sinYaw * cosRoll) * width,
    0,
    (sinYaw * sinPitch * cosRoll - cosYaw * sinRoll) * height,
    cosPitch * cosRoll * height,
    (sinYaw * sinRoll + cosYaw * sinPitch * cosRoll) * height,
    0,
    sinYaw * cosPitch * depth,
    -sinPitch * depth,
    cosYaw * cosPitch * depth,
    0,
    x,
    y,
    z,
    1,
  ]);
}

export const moveBy = (position: Vector) => compose(position, ORIGIN, ONES);
export const IDENTITY = moveBy(ORIGIN);

/** The turn of a matrix without scale, in the three angles compose() takes. */
export const anglesOf = (matrix: Matrix): Vector => [
  Math.asin(clamp(-matrix[9], -1, 1)),
  Math.atan2(matrix[8], matrix[10]),
  Math.atan2(matrix[1], matrix[5]),
];

/** The same turn as one turn round one axis, so that half of it is really half way. */
export function quaternionOf(angles: Vector): [number, number, number, number] {
  const [cosPitch, cosYaw, cosRoll] = mapVector(angles, (angle) => Math.cos(angle / 2));
  const [sinPitch, sinYaw, sinRoll] = mapVector(angles, (angle) => Math.sin(angle / 2));
  return [
    sinPitch * cosYaw * cosRoll + cosPitch * sinYaw * sinRoll,
    cosPitch * sinYaw * cosRoll - sinPitch * cosYaw * sinRoll,
    cosPitch * cosYaw * sinRoll - sinPitch * sinYaw * cosRoll,
    cosPitch * cosYaw * cosRoll + sinPitch * sinYaw * sinRoll,
  ];
}

export function matrixOf(placement: Placement): Matrix {
  const [x, y, z, , , , , width, height, depth] = placement;
  const turn = placement.slice(3, 7);
  const length = Math.hypot(...turn) || 1;
  const [i, j, k, real] = turn.map((value) => value / length);
  return new Float32Array([
    (1 - 2 * (j * j + k * k)) * width,
    2 * (i * j + k * real) * width,
    2 * (i * k - j * real) * width,
    0,
    2 * (i * j - k * real) * height,
    (1 - 2 * (i * i + k * k)) * height,
    2 * (j * k + i * real) * height,
    0,
    2 * (i * k + j * real) * depth,
    2 * (j * k - i * real) * depth,
    (1 - 2 * (i * i + j * j)) * depth,
    0,
    x,
    y,
    z,
    1,
  ]);
}

/** Half way there takes the shorter way round. */
export function mixPlacements(from: Placement, to: Placement, share: number): Placement {
  const isLongWay = from[3] * to[3] + from[4] * to[4] + from[5] * to[5] + from[6] * to[6] < 0;
  return to.map((value, index) => mix(from[index], index > 2 && index < 7 && isLongWay ? -value : value, share));
}

/** Moves a place by a matrix, or only turns a direction when `weight` is 0. */
export const transform = (matrix: Matrix, [x, y, z]: ArrayLike<number> & Iterable<number>, weight = 1): Vector => [
  matrix[0] * x + matrix[4] * y + matrix[8] * z + matrix[12] * weight,
  matrix[1] * x + matrix[5] * y + matrix[9] * z + matrix[13] * weight,
  matrix[2] * x + matrix[6] * y + matrix[10] * z + matrix[14] * weight,
];
/** Turned inside out, as by one scale below zero. Then the corners of its faces run the other way round. */
export const isMirrored = (matrix: Matrix) =>
  dot([matrix[0], matrix[1], matrix[2]], cross([matrix[4], matrix[5], matrix[6]], [matrix[8], matrix[9], matrix[10]])) < 0;
export const positionOf = (matrix: Matrix): Vector => [matrix[12], matrix[13], matrix[14]];
/** How deep a place lies in the picture, for a view with perspective. */
export const depthOf = (view: Matrix, [x, y, z]: Vector) => view[3] * x + view[7] * y + view[11] * z + view[15];

export function invert(matrix: Matrix): Matrix {
  /** The determinants of the two by two parts of the first two columns, then of the last two. */
  const pair = (first: number, second: number, i: number, j: number) => matrix[first + i] * matrix[second + j] - matrix[first + j] * matrix[second + i];
  const [left01, left02, left03, left12, left13, left23] = [pair(0, 4, 0, 1), pair(0, 4, 0, 2), pair(0, 4, 0, 3), pair(0, 4, 1, 2), pair(0, 4, 1, 3), pair(0, 4, 2, 3)];
  const [right01, right02, right03, right12, right13, right23] = [pair(8, 12, 0, 1), pair(8, 12, 0, 2), pair(8, 12, 0, 3), pair(8, 12, 1, 2), pair(8, 12, 1, 3), pair(8, 12, 2, 3)];
  const determinant = left01 * right23 - left02 * right13 + left03 * right12 + left12 * right03 - left13 * right02 + left23 * right01;
  /** One number of the adjugate: a column of the matrix against three of the parts. */
  const part = (column: number, i: number, j: number, k: number, one: number, two: number, three: number) =>
    matrix[column + i] * one - matrix[column + j] * two + matrix[column + k] * three;
  return Float32Array.from(
    [
      part(4, 1, 2, 3, right23, right13, right12),
      -part(0, 1, 2, 3, right23, right13, right12),
      part(12, 1, 2, 3, left23, left13, left12),
      -part(8, 1, 2, 3, left23, left13, left12),
      -part(4, 0, 2, 3, right23, right03, right02),
      part(0, 0, 2, 3, right23, right03, right02),
      -part(12, 0, 2, 3, left23, left03, left02),
      part(8, 0, 2, 3, left23, left03, left02),
      part(4, 0, 1, 3, right13, right03, right01),
      -part(0, 0, 1, 3, right13, right03, right01),
      part(12, 0, 1, 3, left13, left03, left01),
      -part(8, 0, 1, 3, left13, left03, left01),
      -part(4, 0, 1, 2, right12, right02, right01),
      part(0, 0, 1, 2, right12, right02, right01),
      -part(12, 0, 1, 2, left12, left02, left01),
      part(8, 0, 1, 2, left12, left02, left01),
    ],
    (value) => value / determinant,
  );
}

/** What an eye sees that looks from one place to another. */
export function lookAt(eye: Vector, target: Vector): Matrix {
  const back = normalize(subtract(eye, target));
  const right = normalize(cross(Math.abs(back[1]) > 0.999 ? [0, 0, 1] : [0, 1, 0], back));
  const up = cross(back, right);
  return new Float32Array([right[0], up[0], back[0], 0, right[1], up[1], back[1], 0, right[2], up[2], back[2], 0, -dot(right, eye), -dot(up, eye), -dot(back, eye), 1]);
}

export const perspective = (fieldOfView: number, aspect: number, near: number, far: number): Matrix => {
  const scale = 1 / Math.tan(fieldOfView / 2);
  return new Float32Array([scale / aspect, 0, 0, 0, 0, scale, 0, 0, 0, 0, (far + near) / (near - far), -1, 0, 0, (2 * far * near) / (near - far), 0]);
};
/** Without perspective: a cube round the origin, as the sun sees it. */
export const orthographic = (half: number): Matrix => new Float32Array([1 / half, 0, 0, 0, 0, 1 / half, 0, 0, 0, 0, -1 / (2 * half), 0, 0, 0, -1, 1]);

/** A smooth curve through the two middle ones of four numbers. */
export const throughPoints = (before: number, from: number, to: number, after: number, share: number) =>
  from + 0.5 * share * (to - before + share * (2 * before - 5 * from + 4 * to - after + share * (3 * (from - to) + after - before)));

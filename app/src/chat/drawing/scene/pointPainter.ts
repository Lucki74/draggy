import { colorOf, farToNear, isSeen, solidityOf } from "./appearance";
import type { Light } from "./light";
import { buildMesh, groundMesh, type Mesh, NUMBERS_PER_VERTEX } from "./meshes";
import { clamp, compose, depthOf, dot, isMirrored, mapVector, type Matrix, mix, normalize, ORIGIN, positionOf, smoothStep, subtract, transform, type Vector } from "./numbers";
import { halfSizeOf, isOneLayer, orbitOf, reachOf, type Shape, showsFrontOnly } from "./shape";
import type { Stage } from "./stage";

/** Where there is no WebGL: the same shapes, worked out point by point. It can be turned, but has no shadows, floor, halos
 * or shine. Shapes and light are there at once. At rest it is drawn larger, so the edges are smooth. */

/** A picture may take this many milliseconds while something moves. The app must go on. */
const PATIENCE = 120;
const PATIENCE_AT_REST = 4;
const FEWEST_POINTS = 0.13;
const NUMBERS_PER_CORNER = 6;
/** Twice the light looks only a third brighter. */
const GAMMA = 2.2;

interface Board {
  canvas: HTMLCanvasElement;
  pen: CanvasRenderingContext2D;
  picture: ImageData;
  /** One over the distance of what is seen at each point. */
  nearness: Float32Array;
  width: number;
  height: number;
}

function createBoard(document: Document, width: number, height: number): Board | null {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const pen = canvas.getContext("2d");
  return pen && { canvas, pen, picture: pen.createImageData(width, height), nearness: new Float32Array(width * height), width, height };
}

/** How bright it is where the lamps shine as well, for each colour. */
function addLamps(day: number, place: Vector, direction: Vector, { lamps, lampReach }: Light): Vector {
  const sum: Vector = mapVector(ORIGIN, () => day ** GAMMA);
  for (const { place: from, color, power } of lamps) {
    const way = subtract(from, place);
    const away = Math.hypot(...way) || 1;
    const strength = (Math.max(0, (dot(direction, way) / away) * 0.92 + 0.08) * power) / (1 + (away / lampReach) ** 2);
    color.forEach((value, axis) => (sum[axis] += value * strength));
  }
  return mapVector(sum, (value) => value ** (1 / GAMMA));
}

/** Puts a point into the picture unless something nearer is there. The colour goes from 0 to 255. */
function setPoint({ picture, nearness }: Board, point: number, near: number, red: number, green: number, blue: number, opacity: number, hides: boolean): void {
  if (near <= nearness[point]) return;
  const { data } = picture;
  const index = point * 4;
  if (opacity >= 1) {
    data[index] = red;
    data[index + 1] = green;
    data[index + 2] = blue;
    data[index + 3] = 255;
  } else {
    const behind = (data[index + 3] / 255) * (1 - opacity);
    const sum = opacity + behind;
    data[index] = (red * opacity + data[index] * behind) / sum;
    data[index + 1] = (green * opacity + data[index + 1] * behind) / sum;
    data[index + 2] = (blue * opacity + data[index + 2] * behind) / sum;
    data[index + 3] = sum * 255;
  }
  if (hides) nearness[point] = near;
}

/** How a shape is coloured: one colour, or three over the height of a surface. */
interface Paint {
  low: Vector;
  middle: Vector;
  top: Vector;
  /** Nothing when the shape has one colour. */
  climb: number;
  opacity: number;
}

function paintOf(shape: Shape, stage: Stage, night: number): Paint {
  const { palette } = stage;
  const inBytes = (color: Vector) => mapVector(color, (value) => value * 255);
  const low = mapVector(inBytes(colorOf(shape, stage)), (value) => Math.max(value, night * 46));
  const { field } = shape;
  const opacity = solidityOf(shape, stage);
  if (!shape.land || !field || field.colors.length < 2) return { low, middle: low, top: low, climb: 0, opacity };
  const { colors, size } = field;
  const top = inBytes(palette.toneOf(colors[colors.length - 1]));
  const middle = colors.length > 2 ? inBytes(palette.toneOf(colors[colors.length >> 1])) : mapVector(top, (value, axis) => (value + low[axis]) / 2);
  return { low, middle, top, climb: size[1] * shape.scale[1] || 1, opacity };
}

/** The part of a wide ground that is not yet lost in the distance, as a flat square. */
function groundMatrix(shape: Shape, center: Vector, reach: number): Matrix {
  const place = positionOf(shape.fullMatrix);
  const half = reachOf(shape, shape.fullMatrix, halfSizeOf(shape));
  const low = mapVector(place, (value, axis) => Math.max(value - half[axis], center[axis] - reach));
  const high = mapVector(place, (value, axis) => Math.min(value + half[axis], center[axis] + reach));
  return compose([(low[0] + high[0]) / 2, place[1] + half[1], (low[2] + high[2]) / 2], ORIGIN, [Math.max(0, high[0] - low[0]), 1, Math.max(0, high[2] - low[2])]);
}

/** The corners of a mesh on the picture. */
interface Corners {
  /** For each corner: across, down, one over the distance (or -1 behind the eye), and how bright each colour is. */
  numbers: Float32Array;
  /** How far up the colours of a surface it is. */
  climb: Float32Array;
  /** For a ground: its way from the middle of the scene, over the distance. */
  east: Float32Array;
  south: Float32Array;
}

export interface PointPainter {
  paint(canvas: HTMLCanvasElement, stage: Stage, light: Light, isMoving: boolean): void;
}

/** `patience` is the time for a picture in motion. Tests give it another one. */
export function createPointPainter(document: Document, patience = PATIENCE): PointPainter {
  const { performance } = document.defaultView ?? window;
  const meshes = new WeakMap<Shape, { source: number[]; rows?: number[][]; detail: number; mesh: Mesh }>();
  /** The share of points that this computer can draw in time. */
  const shares = { moving: 1, resting: 2 };
  let board: Board | null = null;
  let ground: Mesh | null = null;

  const meshOf = (shape: Shape, detail: number): Mesh => {
    if (shape.isGround) return (ground ??= groundMesh());
    const { mesh, measures: source, land } = shape;
    const kept = meshes.get(shape);
    if (kept?.source === source && kept.rows === land?.rows && kept.detail === detail) return kept.mesh;
    const built = mesh ? buildMesh({ mesh, measures: source, land }, detail) : { vertices: [], triangles: [] };
    meshes.set(shape, { source, rows: land?.rows, detail, mesh: built });
    return built;
  };

  const placeCorners = (shape: Shape, mesh: Mesh, matrix: Matrix, scale: number, climb: number, stage: Stage, light: Light): Corners => {
    const { eye, projection, width, height, room } = stage;

    const { sun, sunColor, daylight, lamps } = light;
    const sunPower = 0.58 * daylight * Math.min(1, sunColor[1] / 1.42);
    const skyPower = mix(0.7, 1, daylight);
    const count = mesh.vertices.length / NUMBERS_PER_VERTEX;
    const corners: Corners = { numbers: new Float32Array(count * NUMBERS_PER_CORNER), climb: new Float32Array(count), east: new Float32Array(count), south: new Float32Array(count) };
    const unstretch = mapVector([0, 4, 8], (column) => 1 / (matrix[column] ** 2 + matrix[column + 1] ** 2 + matrix[column + 2] ** 2 || 1));
    for (let corner = 0; corner < count; corner += 1) {
      const start = corner * NUMBERS_PER_VERTEX;
      const local: Vector = [mesh.vertices[start + 3], mesh.vertices[start + 4], mesh.vertices[start + 5]];
      const place = transform(matrix, [mesh.vertices[start], mesh.vertices[start + 1], mesh.vertices[start + 2]]);
      let direction = normalize(transform(matrix, mapVector(local, (value, axis) => value * unstretch[axis]), 0));
      const isAway = dot(direction, subtract(eye, place)) < 0;
      if (isAway && shape.kind !== "sphere") direction = mapVector(direction, (value) => -value);
      const depth = depthOf(projection, place);
      const [x, y] = transform(projection, place);
      const near = depth > 0.01 ? 1 / depth : 0;
      const index = corner * NUMBERS_PER_CORNER;
      corners.numbers[index] = ((x / depth) * 0.5 + 0.5) * width * scale;
      corners.numbers[index + 1] = (0.5 - (y / depth) * 0.5) * height * scale;
      // Where two faces lie in one plane, the later shape of the page is seen.
      corners.numbers[index + 2] = near ? (1 + 2e-6 * shape.order) * near : -1;
      const day = shape.isGlowing ? 1.08 : (0.46 + 0.12 * direction[1]) * skyPower + sunPower * Math.max(0, dot(direction, sun));
      const [red, green, blue] = lamps.length && !shape.isGlowing ? addLamps(day, place, direction, light) : [day, day, day];
      // The cut sides of a surface are dark.
      const share = climb && !local[1] ? 0.6 : 1;
      corners.numbers[index + 3] = red * share;
      corners.numbers[index + 4] = green * share;
      corners.numbers[index + 5] = blue * share;
      corners.east[corner] = (place[0] - room.center[0]) * near;
      corners.south[corner] = (place[2] - room.center[2]) * near;
      if (climb) corners.climb[corner] = clamp((place[1] - matrix[13]) / climb);
    }
    return corners;
  };

  /** Says whether it was done in time. */
  const fillTriangles = (target: Board, shape: Shape, triangles: number[], corners: Corners, paint: Paint, fadesAt: number, isLate: () => boolean): boolean => {
    const { numbers, climb, east, south } = corners;
    const { low, middle, top, opacity } = paint;
    const isClear = opacity < 1 && !shape.isGround;
    const isFrontOnly = !shape.isGround && showsFrontOnly(shape, isClear);
    const back = isMirrored(shape.fullMatrix) ? -1 : 1;
    const hides = !isClear || !isOneLayer(shape);
    const channel = (axis: number, share: number) =>
      paint.climb ? (share < 0.5 ? mix(low[axis], middle[axis], share * 2) : mix(middle[axis], top[axis], share * 2 - 1)) : low[axis];
    for (let i = 0; i < triangles.length; i += 3) {
      if (i % 768 === 0 && isLate()) return false;
      const [first, second, third] = [triangles[i], triangles[i + 1], triangles[i + 2]];
      const [a, b, c] = [first * NUMBERS_PER_CORNER, second * NUMBERS_PER_CORNER, third * NUMBERS_PER_CORNER];
      if (numbers[a + 2] < 0 || numbers[b + 2] < 0 || numbers[c + 2] < 0) continue;
      const [ax, ay, bx, by, cx, cy] = [numbers[a], numbers[a + 1], numbers[b], numbers[b + 1], numbers[c], numbers[c + 1]];
      const area = (bx - ax) * (cy - ay) - (by - ay) * (cx - ax);
      if (!area || (isFrontOnly && area * back > 0)) continue;
      const left = Math.max(0, Math.ceil(Math.min(ax, bx, cx) - 0.5));
      const right = Math.min(target.width - 1, Math.floor(Math.max(ax, bx, cx) - 0.5));
      const upper = Math.max(0, Math.ceil(Math.min(ay, by, cy) - 0.5));
      const lower = Math.min(target.height - 1, Math.floor(Math.max(ay, by, cy) - 0.5));
      const stepU = (by - cy) / area;
      const stepV = (cy - ay) / area;
      for (let y = upper; y <= lower; y += 1) {
        // The shares of the three corners at this point. They change by the same step from one point to the next.
        let u = ((bx - left - 0.5) * (cy - y - 0.5) - (by - y - 0.5) * (cx - left - 0.5)) / area;
        let v = ((cx - left - 0.5) * (ay - y - 0.5) - (cy - y - 0.5) * (ax - left - 0.5)) / area;
        for (let x = left, point = y * target.width + left; x <= right; x += 1, point += 1, u += stepU, v += stepV) {
          const w = 1 - u - v;
          if (u < -1e-6 || v < -1e-6 || w < -1e-6) continue;
          const near = u * numbers[a + 2] + v * numbers[b + 2] + w * numbers[c + 2];
          const red = u * numbers[a + 3] + v * numbers[b + 3] + w * numbers[c + 3];
          const green = u * numbers[a + 4] + v * numbers[b + 4] + w * numbers[c + 4];
          const blue = u * numbers[a + 5] + v * numbers[b + 5] + w * numbers[c + 5];
          const share = paint.climb ? u * climb[first] + v * climb[second] + w * climb[third] : 0;
          let solidity = opacity;
          if (shape.isGround) {
            const away = Math.hypot(u * east[first] + v * east[second] + w * east[third], u * south[first] + v * south[second] + w * south[third]) / near;
            solidity = shape.opacity * (1 - smoothStep(clamp((away / fadesAt - 1) / 1.6)));
          }
          setPoint(target, point, near, Math.min(255, channel(0, share) * red), Math.min(255, channel(1, share) * green), Math.min(255, channel(2, share) * blue), solidity, hides);
        }
      }
    }
    return true;
  };

  /** The way round something, as a thin line behind what stands in front of it. */
  const drawOrbit = (target: Board, shape: Shape, scale: number, stage: Stage) => {
    const orbit = orbitOf(shape);
    if (!orbit) return;
    const { center, radius } = orbit;
    const { projection, width, height } = stage;
    const [red, green, blue] = mapVector(colorOf(shape, stage), (value) => value * 255);
    const steps = 1400 * scale;
    let before = -1;
    for (let i = 0; i < steps; i += 1) {
      const angle = (i / steps) * 2 * Math.PI;
      const [x, y, z] = center.position;
      const local: Vector = [x + radius * Math.cos(angle), y + shape.position[1], z + radius * Math.sin(angle)];
      const place = center.parent ? transform(center.parent.matrix, local) : local;
      const depth = depthOf(projection, place);
      const [across, up] = transform(projection, place);
      const column = Math.floor(((across / depth) * 0.5 + 0.5) * width * scale);
      const row = Math.floor((0.5 - (up / depth) * 0.5) * height * scale);
      const point = row * target.width + column;
      if (point === before || depth < 0.01 || column < 0 || row < 0 || column >= target.width || row >= target.height) continue;
      before = point;
      setPoint(target, point, 1 / depth, red, green, blue, 0.45, false);
    }
  };

  /** Draws everything with this share of points, or says that it takes too long. */
  const drawAll = (target: Board, scale: number, stage: Stage, light: Light, isLate: () => boolean): boolean => {
    const { shapes, eye, room, detail } = stage;
    const shown = [...shapes.values()].filter((shape) => isSeen(shape, stage));
    const isSolid = (shape: Shape) => solidityOf(shape, stage) === 1;
    const clear = farToNear(shown.filter((shape) => !isSolid(shape)), eye);

    const fadesAt = room.radius * 1.7;
    for (const shape of [...shown.filter(isSolid), ...clear]) {
      const mesh = meshOf(shape, detail);
      if (isLate()) return false;
      const paint = paintOf(shape, stage, light.night);
      const matrix = shape.isGround ? groundMatrix(shape, room.center, fadesAt * 2.6) : shape.fullMatrix;
      const corners = placeCorners(shape, mesh, matrix, scale, paint.climb, stage, light);
      if (!fillTriangles(target, shape, mesh.triangles, corners, paint, fadesAt, isLate)) return false;
    }
    for (const shape of shown) drawOrbit(target, shape, scale, stage);
    return true;
  };

  return {
    paint(canvas, stage, light, isMoving) {
      const way = isMoving ? "moving" : "resting";
      const limit = patience * (isMoving ? 1 : PATIENCE_AT_REST);
      for (;;) {
        const scale = shares[way];
        const [width, height] = [stage.width, stage.height].map((length) => Math.max(1, Math.round(length * scale)));
        if (board?.width !== width || board.height !== height) board = createBoard(document, width, height);
        if (!board) return;
        board.nearness.fill(0);
        board.picture.data.fill(0);
        const begun = performance.now();
        const isLate = () => scale > FEWEST_POINTS * (isMoving ? 1 : 2) && performance.now() - begun > limit;
        if (drawAll(board, scale, stage, light, isLate)) break;
        // Begun again with half the points in both directions, and from now on always.
        shares[way] /= 2;
      }
      board.pen.putImageData(board.picture, 0, 0);
      const pen = canvas.getContext("2d");
      if (!pen) return;
      pen.clearRect(0, 0, canvas.width, canvas.height);
      pen.imageSmoothingQuality = "high";
      pen.drawImage(board.canvas, 0, 0, canvas.width, canvas.height);
    },
  };
}

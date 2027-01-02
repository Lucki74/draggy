import type { Land, MeshKind } from "./meshes";
import { mapVector, type Matrix, ORIGIN, type Placement, type Vector } from "./numbers";

export type ShapeKind =
  | "bars"
  | "box"
  | "circle"
  | "cone"
  | "cylinder"
  | "dome"
  | "gear"
  | "group"
  | "land"
  | "light"
  | "line"
  | "pipe"
  | "plane"
  | "ring"
  | "sphere"
  | "text"
  | "torus";

/** One `animation` attribute: a property on its way to a value, driven by time or by a control of the page. */
export interface Motion {
  /** "position", "rotation", "scale", one axis such as "position.y", or one of the plain properties. */
  property: string;
  from: Vector | null;
  to: Vector;
  fromColor?: string;
  toColor: string;
  duration: number;
  loops: number;
  isAlternating: boolean;
  easing: string;
  /** A slider, a checkbox or a number field that stands for the time. */
  control: { selector: string; low?: number; high?: number; input?: HTMLInputElement | null; progress?: number } | null;
}

/** What one element asks for. Everything here comes from its attributes and nothing changes it but the next reading. */
export interface ShapeDescription {
  kind: ShapeKind;
  /** Null for what draws nothing itself: a group, a light, a name, a field of bars. */
  mesh: MeshKind | null;
  /** The numbers its mesh is built from. Two shapes with the same ones share a mesh. */
  measures: number[];
  position: Vector;
  /** In radians, in the order A-Frame turns. */
  rotation: Vector;
  scale: Vector;
  /** How far the mesh is stretched, apart from the scale, which also reaches what is in the shape. */
  size: Vector;
  color: string;
  opacity: number;
  isGlowing: boolean;
  isHidden: boolean;
  label: string;
  title: string;
  motions: Motion[];
  /** Where the middle of the mesh is, and its half size, when the mesh is not around the origin. */
  shift?: Vector;
  halfSize?: Vector;
  spring?: { turns: number; radius: number };
  /** Between which places or shapes it runs. */
  ends?: [string, string];
  /** The selector of the surfaces it stands on. */
  standsOn?: string;
  footWidth: number;
  /** Width, height and depth of a surface or a field of bars, and its colours from low to high. */
  field?: { size: Vector; colors: string[] };
  /** The colour of a bar, between two of its field. */
  ramp?: { from: string; to: string; share: number };

  light?: { type: string; power: number; isSun: boolean };
  /** A plane written without a turn at the height of the floor. It may be meant to lie. */
  mayLie?: boolean;
  /** Not when it is written that the view need not show it. */
  countsForView: boolean;
}

/** A name on the edge of a field of bars. */
export interface AxisName {
  text: string;
  place: Vector;
  isRow: boolean;
  isShown: boolean;
}

export interface Shape extends ShapeDescription {
  key: string;
  /** The attributes it was read from. With the same ones there is nothing to do. */
  source: string;
  element: Element;
  parent: Shape | null;
  /** Its number among the copies of a repeated element. */
  copy: number;
  bornAt: number;
  changedAt?: number;
  /** A script or a slider changes it all the time, so it follows at once. */
  isDriven: boolean;
  /** The least and the most a script has turned it so far, for each of its angles. */
  turnedBetween?: [low: Vector, high: Vector];
  /** Its number in the page. Where two faces lie in one plane, the later shape is seen. */
  order: number;

  placement: Placement | null;
  placementBefore: Placement | null;
  /** Where it is on the way from one to the other. A new change starts from here. */
  shownPlacement: Placement | null;
  /** Position, turn and scale with those of its parents. */
  matrix: Matrix;
  /** The same with its own size: from the mesh to the scene. */
  fullMatrix: Matrix;
  yaw: number;
  /** Nothing of its own moves it until the next reading. */
  isAtRest: boolean;
  /** It stands elsewhere than in the last picture. */
  hasMoved: boolean;
  /** How far it was lifted onto what it stands on. */
  lift: number;
  /** The properties an animation changes, as they were written. */
  written?: Partial<Record<PlainProperty, number>>;
  isGone: boolean;
  isTied: boolean;
  /** Between which places it was tied last. */
  tiedBetween?: string;
  length?: number;

  land?: Land;
  rowCount: number;
  /** The text its rows were read from, once it was complete. */
  rowsText: string | null;
  /** How many rows of a surface have risen. */
  risen: number;
  axis?: AxisName[];

  /** Much wider than high. */
  isFlat: boolean;
  /** So wide that the view does not count it. It fades away in the distance. */
  isGround: boolean;
  /** Which way a wall of a closed room faces. */
  outward: Vector | null;
  isInWay: boolean;
  /** 1, or less while the shape is in the way of the eye. */
  veil?: number;
  /** Its colour at rest, the one it glides away from, and the one on the screen. */
  restingColor?: Vector;
  colorBefore?: Vector;
  shownColor?: Vector;
  shownPower?: number;
}

export type PlainProperty = "opacity" | "power";
export type Shapes = Map<string, Shape>;

export const isDrawn = (shape: Shape): shape is Shape & { mesh: MeshKind } =>
  shape.mesh !== null && (!shape.ends || shape.isTied) && !(shape.kind === "land" && !shape.land);
export const isShown = (shape: Shape): shape is Shape & { mesh: MeshKind } => !shape.isGone && isDrawn(shape);

/** The half size of its mesh, before its own size and its matrix. */
export function halfSizeOf(shape: Shape): Vector {
  const { kind, mesh, measures } = shape;
  if (shape.halfSize) return shape.halfSize;
  if (kind === "torus") return [measures[0] + measures[1], measures[0] + measures[1], measures[1]];
  if (mesh === "ring") return [measures[1], measures[1], 0.01];
  if (mesh === "tube") {
    const radius = Math.max(measures[0], measures[1]);
    return [radius, 0.5, radius];
  }
  if (kind === "gear") {
    const [teeth, radius, depth, , rim] = measures;
    const outside = rim || radius * (1 + 1.8 / teeth);
    return [outside, outside, depth / 2];
  }
  if (kind === "land" && shape.field) {
    const [width, height, length] = shape.field.size;
    return [width / 2, (height + (shape.land?.base ?? 0)) / 2, length / 2];
  }
  return [0.5, 0.5, kind === "plane" ? 0.01 : 0.5];
}

/** The middle of its mesh. A surface goes up and down from where it is, everything else is round it. */
export const middleOf = ({ kind, field, land }: Shape): Vector => (kind === "land" && field ? [0, (field.size[1] - (land?.base ?? 0)) / 2, 0] : ORIGIN);

/** The axis of its own that a shape is round about, or null for what has corners. */
export type RoundAxis = 0 | 1 | 2 | "every" | null;
export function roundAxisOf({ mesh }: Shape): RoundAxis {
  if (mesh === "sphere") return "every";
  if (mesh === "tube") return 1;
  return mesh === "torus" || mesh === "ring" || mesh === "gear" ? 2 : null;
}

/** How far a shape reaches along a direction. A wheel reaches as far at every moment of its turn, a box doesn't. */
export function reachAlong(matrix: Matrix, half: Vector, round: RoundAxis, [x, y, z]: Vector): number {
  const parts = mapVector([0, 4, 8], (column, index) => Math.abs(matrix[column] * x + matrix[column + 1] * y + matrix[column + 2] * z) * half[index]);
  if (round === null) return parts[0] + parts[1] + parts[2];
  if (round === "every") return Math.hypot(...parts);
  return parts[round] + Math.hypot(parts[(round + 1) % 3], parts[(round + 2) % 3]);
}

function isTurnedByScript(shape: Shape): boolean {
  for (let turned: Shape | null = shape; turned; turned = turned.parent) if (turned.turnedBetween) return true;
  return false;
}

/** How far a shape reaches along the axes of the scene. Until a script turns it, the box round it is near enough. */
export function reachOf(shape: Shape, matrix: Matrix, half: Vector): Vector {
  const round = isTurnedByScript(shape) ? roundAxisOf(shape) : null;
  return [reachAlong(matrix, half, round, [1, 0, 0]), reachAlong(matrix, half, round, [0, 1, 0]), reachAlong(matrix, half, round, [0, 0, 1])];
}

/** No part of its outside ever lies in front of another. When it is clear, its front alone is one even layer, and hides
 * nothing that stands in it or behind it. */
export const isOneLayer = ({ mesh, measures }: Shape) =>
  mesh === "box" || mesh === "sphere" || mesh === "plane" || mesh === "ring" || (mesh === "tube" && !measures[4] && Math.abs(measures[3] ?? 360) >= 360);
/** Whether its back is left out. A ring is flat and seen from both sides. */
export const showsFrontOnly = (shape: Shape, isClear: boolean) => shape.kind === "plane" || (isClear && shape.mesh !== "ring" && isOneLayer(shape));

/** What an animation turns round without end: its orbit is drawn as a thin line. */
export function orbitOf(shape: Shape): { center: Shape; radius: number } | null {
  const center = shape.parent;
  if (shape.mesh !== "sphere" || !center?.motions.some((motion) => motion.property === "rotation" && motion.loops === Infinity)) return null;
  const radius = Math.hypot(shape.position[0], shape.position[2]);
  return radius < shape.size[0] ? null : { center, radius };
}

/** Whether its triangles count for the limit of a scene. */
export const weighs = (shape: Shape): shape is Shape & { mesh: MeshKind } => shape.mesh !== null;

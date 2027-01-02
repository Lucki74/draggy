import type { Palette } from "./colors";
import { IDENTITY, type Matrix, type Vector } from "./numbers";
import type { Shape, Shapes } from "./shape";

/** A round slice of the room something takes, seen alike from every side: how far out, how high its middle, half its height. */
export type Slice = [reach: number, middle: number, halfHeight: number];

/** The room the whole scene takes. The view goes there. */
export interface Room {
  center: Vector;
  radius: number;
  slices: Slice[];
  floor: number;
  standsOnFloor: boolean;
  /** Its size in words, to notice a change, and when it changed. */
  size: string;
  changedAt: number;
}

/** What every part of a scene works on. One owner, `createScene`, and it lives as long as the scene. */
export interface Stage {
  readonly view: Window & typeof globalThis;
  readonly palette: Palette;
  /** The user wants no motion. */
  readonly isStill: boolean;
  readonly shapes: Shapes;
  lamps: Shape[];
  /** Shapes that others name in `start` and `end`, found once for each reading. */
  readonly named: Map<string, Shape[]>;
  sky: string;
  /** Milliseconds this scene has been seen, and for how long its animations have run: without end when nothing may move. */
  clock: number;
  motionClock: number;
  room: Room;
  /** How finely round shapes are cut. */
  detail: number;
  width: number;
  height: number;
  eye: Vector;
  /** From the scene to the picture. */
  projection: Matrix;
  /** Something moved, came or went since the shadows were drawn. */
  areShadowsOld: boolean;
  /** Asks for another picture. */
  wake(): void;
}

export const createStage = (parts: Pick<Stage, "view" | "palette" | "isStill" | "wake">): Stage => ({
  ...parts,
  shapes: new Map(),
  lamps: [],
  named: new Map(),
  sky: "",
  clock: 0,
  motionClock: parts.isStill ? Infinity : 0,
  room: { center: [0, 0.6, 0], radius: 2.2, slices: [], floor: 0, standsOnFloor: true, size: "", changedAt: 0 },
  detail: 1,
  width: 0,
  height: 0,
  eye: [0, 0, 5],
  projection: IDENTITY,
  areShadowsOld: true,
});

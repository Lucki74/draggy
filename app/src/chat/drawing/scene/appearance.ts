import { clamp, dot, easeOut, invert, mapVector, mix, mixVectors, normalize, positionOf, subtract, transform, type Vector } from "./numbers";
import { progressAt } from "./motion";
import { GLIDE } from "./placing";
import { halfSizeOf, isShown, middleOf, reachAlong, type Shape } from "./shape";
import type { Stage } from "./stage";

/** How far a shape has arrived, and in what colour and how solid it is at this moment. */

/** Its lines come first, then its faces fill it from below. After this many milliseconds it stands. */
export const ARRIVAL = 1100;
export const linesOf = (shape: Shape, clock: number) => clamp((clock - shape.bornAt) / 420) * 1.15;
export const fillOf = (shape: Shape, clock: number) => clamp((clock - shape.bornAt - 240) / 520) * 1.12;

/** How many rows more than it has a surface must rise until its last row stands. */
const LAST_ROW = 1.5;
export const isRising = (shape: Shape) => shape.kind === "land" && shape.rowCount > 1 && shape.risen < shape.rowCount + LAST_ROW;
export function rise(shape: Shape, share: number): void {
  shape.risen += (shape.rowCount + LAST_ROW + 0.1 - shape.risen) * share;
}
export const standWhole = (shape: Shape) => {
  if (shape.kind === "land") shape.risen = shape.rowCount + LAST_ROW;
};

/** The axis along which a shape is uncovered: upwards, or along its longest side when it is so low that all of it would
 * light up at once. */
export function uncoveredAlong(shape: Shape): 0 | 1 | 2 {
  const half = halfSizeOf(shape);
  const [across, up, along] = mapVector([0, 1, 2], (axis) => half[axis] * Math.hypot(shape.fullMatrix[axis * 4], shape.fullMatrix[axis * 4 + 1], shape.fullMatrix[axis * 4 + 2]));
  if (up >= 0.06 * Math.max(across, along)) return 1;
  return across >= along ? 0 : 2;
}

const ownColor = ({ field, color }: Shape) => field?.colors[0] ?? color;

/** 1 for solid. Less for an opacity, a colour with one, and for what is in the way of the eye. */
export function solidityOf(shape: Shape, { palette }: Stage): number {
  const isPainted = !shape.ramp && shape.kind !== "land";
  return shape.opacity * (shape.veil ?? 1) * (isPainted ? palette.opacityOf(ownColor(shape)) : 1);
}

/** Whether it is there to be drawn. What is fully clear would cost as much as the rest and hide a halo behind it. */
export const isSeen = (shape: Shape, stage: Stage) => isShown(shape) && stage.clock >= shape.bornAt && solidityOf(shape, stage) > 0;

/** How far the nearest place of a shape is from the eye. */
function gapTo(shape: Shape, eye: Vector): number {
  const { fullMatrix, mesh } = shape;
  const half = halfSizeOf(shape);
  if (mesh === "sphere") return Math.hypot(...subtract(positionOf(fullMatrix), eye)) - reachAlong(fullMatrix, half, "every", [1, 0, 0]);
  const middle = middleOf(shape);
  const seen = transform(invert(fullMatrix), eye);
  return Math.hypot(...subtract(transform(fullMatrix, mapVector(seen, (value, axis) => clamp(value, middle[axis] - half[axis], middle[axis] + half[axis]))), eye));
}

/** Clear things from the furthest to the nearest. What stands in a shell is further away than the front of the shell. */
export function farToNear(shapes: Shape[], eye: Vector): Shape[] {
  const gaps = new Map(shapes.map((shape) => [shape, gapTo(shape, eye)]));
  return [...shapes].sort((a, b) => (gaps.get(b) ?? 0) - (gaps.get(a) ?? 0));
}

/** A colour that a script changes glides like a place does. */
export function colorOf(shape: Shape, { palette, clock, motionClock }: Stage): Vector {
  const { ramp } = shape;
  let goal = ramp ? mixVectors(palette.toneOf(ramp.from), palette.toneOf(ramp.to), ramp.share) : palette.toneOf(ownColor(shape));
  const isGliding = !shape.isDriven && shape.changedAt !== undefined && clock - shape.changedAt < GLIDE + 40;
  if (shape.restingColor && isGliding) {
    shape.colorBefore ??= shape.restingColor;
    shape.shownColor = mixVectors(shape.colorBefore, goal, easeOut((clock - (shape.changedAt ?? 0)) / GLIDE));
    return shape.shownColor;
  }
  shape.colorBefore = undefined;
  for (const motion of shape.motions) {
    const share = motion.property === "color" ? progressAt(motion, motionClock) : null;
    if (share !== null) goal = mixVectors(motion.fromColor ? palette.toneOf(motion.fromColor) : goal, palette.toneOf(motion.toColor), share);
  }
  shape.restingColor = shape.shownColor = goal;
  return goal;
}

/** What is in the way of the eye becomes nearly clear, and solid again when one looks from the other side. Says whether
 * anything of it still changes. */
export function veilWalls(stage: Stage, pace: number): boolean {
  let isChanging = false;
  const toEye = normalize(subtract(stage.eye, stage.room.center));
  for (const shape of stage.shapes.values()) {
    // The two limits lie apart, so that it does not flicker between them.
    shape.isInWay = shape.outward !== null && dot(shape.outward, toEye) > (shape.isInWay ? 0.1 : 0.2);
    const goal = shape.isInWay ? 0.1 : 1;
    if (shape.veil === goal) continue;
    isChanging = true;
    stage.areShadowsOld = true;
    const veil = stage.isStill || shape.veil === undefined ? goal : mix(shape.veil, goal, pace * 1.5);
    const isThere = Math.abs(veil - goal) <= 0.01;
    if (!isThere) stage.wake();
    shape.veil = isThere ? goal : veil;
  }
  return isChanging;
}

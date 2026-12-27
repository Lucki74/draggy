import { finite } from "./limits";
import { clamp, mapVector, mix, RADIANS, type Vector } from "./numbers";
import { isDrawn, type Motion, type PlainProperty, type Shape } from "./shape";
import type { Stage } from "./stage";

/** What an `animation` attribute makes of a property at this moment. */

/** A time, or one of the two ends of every way: where it begins, or where it leads. */
export type Moment = number | "start" | "goal";

const PLAIN_PROPERTIES = new Map<string, PlainProperty>([
  ["opacity", "opacity"],
  ["intensity", "power"],
]);

const easeInOut = (share: number) => (share < 0.5 ? 2 * share * share : 1 - 2 * (1 - share) ** 2);

function shareAt({ duration, loops, isAlternating, easing }: Motion, time: number): number {
  const turns = time / duration;
  const isOver = turns >= loops;
  // The last loop ends at its end, not at the beginning of one more.
  const whole = isOver ? Math.ceil(loops) - 1 : Math.floor(turns);
  const share = isOver ? 1 : turns - whole;
  const directed = isAlternating && whole % 2 === 1 ? 1 - share : share;
  return easing === "linear" ? directed : easeInOut(directed);
}

const isRunning = ({ control, duration, loops }: Motion, time: number) => !control && time < duration * loops;

/** How far a motion is on its way, or null when it changes nothing. */
export function progressAt(motion: Motion, moment: Moment): number | null {
  if (motion.control) return motion.control.progress ?? 0;
  if (typeof moment === "string") return moment === "goal" ? 1 : 0;
  // Without motion the clock stands at infinity: what comes to an end is there, and the rest stays as it was written.
  return moment === Infinity && motion.loops === Infinity ? null : shareAt(motion, moment);
}

/** Whether a motion can change what is seen of a shape. */
function isEffective(motion: Motion, shape: Shape): boolean {
  const { property, fromColor, toColor } = motion;
  const [name] = property.split(".");
  const { kind, light, motions, ramp, field } = shape;
  if (light) {
    const hasPlace = light.isSun || light.type === "point" || light.type === "spot";
    if (name === "position" ? !hasPlace : name !== "color" && name !== "intensity") return false;
  } else if (name === "intensity" || (kind === "group" && (name === "color" || name === "opacity"))) return false;
  // Without a beginning of its own it starts where the other motions have led.
  const isAlone = motions.every((other) => other === motion || !other.property.startsWith(name));
  if (name === "color") return fromColor === undefined ? !isAlone || Boolean(ramp ?? field) || shape.color !== toColor : fromColor !== toColor;
  if (!motion.from && !isAlone) return true;
  const plain = PLAIN_PROPERTIES.get(name);
  const written: Vector = plain ? [shape.written?.[plain] ?? readPlain(shape, plain), 0, 0] : shape[name as "position" | "rotation" | "scale"];
  const goal = animated([motion], name, written, "goal");
  return animated([motion], name, written, "start").some((value, index) => value !== goal[index]);
}

/** Whether an animation runs of which something can be seen. What cannot be seen must not keep a scene drawing. */
export function isAnyRunning({ shapes, motionClock }: Stage): boolean {
  const present = [...shapes.values()].filter(({ isGone }) => !isGone);
  const running = present.filter((shape) => shape.motions.some((motion) => isRunning(motion, motionClock) && isEffective(motion, shape)));
  if (!running.length) return false;
  // Something may be tied to a group with nothing in it.
  if (present.some(({ ends, standsOn }) => ends ?? standsOn)) return true;
  const filled = new Set<Shape>();
  for (const shape of present) {
    if (!isDrawn(shape) && shape.kind !== "text" && shape.kind !== "light") continue;
    for (let whole: Shape | null = shape; whole && !filled.has(whole); whole = whole.parent) filled.add(whole);
  }
  return running.some((shape) => filled.has(shape));
}

/** `property` with every animation of it, or of one of its axes, applied to what the element says. */
export function animated(motions: Motion[], property: string, written: Vector, moment: Moment): Vector {
  const unit = property === "rotation" ? RADIANS : 1;
  let value = written;
  for (const motion of motions) {
    const [name, axis] = motion.property.split(".");
    if (name !== property) continue;
    const share = progressAt(motion, moment);
    if (share === null) continue;
    value = mapVector(value, (current, index) => {
      if (axis && "xyz"[index] !== axis) return current;
      const source = axis ? 0 : index;
      return mix(motion.from ? motion.from[source] * unit : current, motion.to[source] * unit, share);
    });
  }
  return value;
}

export function animatePlain(shape: Shape, time: number): void {
  for (const { property } of shape.motions) {
    const name = PLAIN_PROPERTIES.get(property);
    if (!name) continue;
    shape.written ??= {};
    const written = (shape.written[name] ??= readPlain(shape, name));
    const [value] = animated(shape.motions, property, [written, 0, 0], time);
    if (name !== "power") shape[name] = value;
    else if (shape.light) shape.light.power = value;
  }
}

const readPlain = (shape: Shape, name: PlainProperty) => (name === "power" ? (shape.light?.power ?? 1) : shape[name]);

const valueOf = (input: HTMLInputElement) => (input.type === "checkbox" ? Number(input.checked) : finite(Number(input.value)));

/** How far the slider or switch of a motion is, or null when it is not on the page. */
function goalOf({ element }: Shape, control: NonNullable<Motion["control"]>): number | null {
  if (!control.input?.isConnected) {
    const root = element.getRootNode() as Document | DocumentFragment | Element;
    control.input = root.querySelector<HTMLInputElement>(control.selector);
  }
  const { input } = control;
  if (!input) return null;
  const isSwitch = input.type === "checkbox";
  const low = finite(control.low ?? (isSwitch ? 0 : Number(input.min || 0)));
  const high = finite(control.high ?? (isSwitch ? 1 : Number(input.max || 100)));
  return clamp(finite((valueOf(input) - low) / (high - low || 1)));
}

/** Whether a slider stands elsewhere than what hangs on it. */
export const isBehindControls = ({ shapes }: Stage): boolean =>
  [...shapes.values()].some((shape) => shape.motions.some(({ control }) => control && (goalOf(shape, control) ?? control.progress) !== control.progress));

/** Lets everything that hangs on a slider follow it a little. Says whether anything moved. */
export function followControls({ shapes, isStill }: Stage, share: number): boolean {
  let hasMoved = false;
  for (const shape of shapes.values()) {
    for (const { control } of shape.motions) {
      if (!control) continue;
      const goal = goalOf(shape, control);
      if (goal === null || control.progress === goal) continue;
      hasMoved = true;
      const isThere = control.progress === undefined || isStill || Math.abs(goal - control.progress) < 0.002;
      control.progress = isThere ? goal : mix(control.progress ?? goal, goal, share);
    }
  }
  return hasMoved;
}

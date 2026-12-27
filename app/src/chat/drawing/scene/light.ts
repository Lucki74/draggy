import { brightnessOf } from "./colors";
import { LIMITS } from "./limits";
import { clamp, lookAt, mapVector, type Matrix, mix, multiply, normalize, orthographic, positionOf, type Vector } from "./numbers";
import type { Shape } from "./shape";
import type { Stage } from "./stage";

/** The sun, the lamps and how bright it is without them. */

const NO_LAMP_LIGHT = 1;

export interface Lamp {
  place: Vector;
  color: Vector;
  power: number;
}
export interface Light {
  /** Which way the sun is, its colour with its power, and the scene as the sun sees it. */
  sun: Vector;
  sunColor: Vector;
  sunView: Matrix;
  lamps: Lamp[];
  /** At this distance a lamp has half its power. */
  lampReach: number;
  /** How bright it is where no lamp shines. Lamps alone make the rest darker. */
  daylight: number;
  /** 1 on a dark page, where a black thing gets a little light, or nobody would see it. */
  night: number;
}

const toLinear = (tone: Vector) => mapVector(tone, (value) => value ** 2.2);
const powerOf = (shape: Shape) => shape.light?.power ?? 1;
const typeOf = (shape: Shape) => shape.light?.type;

/** Below the ground it is night. */
function sunOf({ lamps, palette }: Stage): Pick<Light, "sun" | "sunColor"> {
  const lamp = lamps.find((shape) => !shape.isGone && shape.light?.isSun);
  if (!lamp) return { sun: normalize([0.45, 0.85, 0.4]), sunColor: [1.5, 1.42, 1.3] };
  const [x, y, z] = positionOf(lamp.matrix);
  const height = clamp(y / Math.hypot(x, y, z) / 0.05);
  const power = Math.min(LIMITS.sunPower, powerOf(lamp));
  return { sun: normalize([x, Math.max(y, 0.01), z]), sunColor: mapVector(toLinear(palette.toneOf(lamp.color)), (value) => value * 1.5 * power * height) };
}

const nightOf = ({ palette, sky }: Stage) => (brightnessOf(palette.toneOf(palette.mainColorOf(sky) ?? "var(--canvas)")) < 0.25 ? 1 : 0);

/** Several bright lamps together would burn every colour to white. */
function lampsOf(stage: Stage, shown: Shape[]): Lamp[] {
  const { lamps, palette, isStill } = stage;
  const total = shown.reduce((sum, shape) => sum + powerOf(shape), 0);
  const most = lamps.some((shape) => typeOf(shape) === "directional") ? LIMITS.lampPower / 3 : LIMITS.lampPower;
  const share = total > most ? most / total : 1;
  return shown.map((shape) => {
    const power = powerOf(shape);
    shape.shownPower = mix(shape.shownPower ?? power, power, isStill ? 1 : 0.16);
    if (Math.abs(shape.shownPower - power) > 0.01) stage.wake();
    return { place: positionOf(shape.matrix), color: toLinear(palette.toneOf(shape.color)), power: shape.shownPower * 1.15 * share };
  });
}

/** `before` is the daylight of the last picture, if there was one: it glides when a lamp goes on. */
export function lightOf(stage: Stage, before: number | null): Light {
  const { room, lamps } = stage;
  const { sun, sunColor } = sunOf(stage);
  const distance = room.radius * 1.25;
  const sunEye = mapVector(room.center, (value, axis) => value + sun[axis] * distance * 2);
  const burning = lamps.filter((shape) => !shape.isGone);
  const near = burning.filter((shape) => typeOf(shape) === "point" || typeOf(shape) === "spot").slice(0, LIMITS.lamps);
  const others = burning.filter((shape) => !near.includes(shape)).reduce((sum, shape) => sum + powerOf(shape) * 0.6, 0.12);
  const goal = near.length ? clamp(others) : NO_LAMP_LIGHT;
  const daylight = stage.isStill || before === null ? goal : mix(before, goal, 0.12);
  const isThere = Math.abs(daylight - goal) <= 0.01;
  if (!isThere) stage.wake();
  return {
    sun,
    sunColor,
    sunView: multiply(orthographic(distance), lookAt(sunEye, room.center)),
    lamps: lampsOf(stage, near),
    lampReach: room.radius * 1.1,
    daylight: isThere ? goal : daylight,
    night: nightOf(stage),
  };
}

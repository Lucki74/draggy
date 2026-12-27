import { clamp, lookAt, mapVector, type Matrix, mix, multiply, perspective, subtract, type Vector } from "./numbers";
import type { Slice, Stage } from "./stage";

/** From where one looks. It turns round the middle of the scene and stays as close as the scene's room allows. */

const FIELD_OF_VIEW = 0.6;
/** The scene rests with this turn, seen a little from the side. */
export const RESTING_YAW = -0.5;
const STARTS_BEFORE = 0.72;
export const HIGHEST_PITCH = 1.45;
const LEAST_DISTANCE = 1.6;
/** Pixels above the scene for the names on top of it. */
const ROOM_FOR_NAMES = 24;

export interface CameraState {
  yaw: number;
  pitch: number;
  /** Radius and middle of what it looks at. They follow the room of the scene. */
  radius: number;
  center: Vector | null;
  /** How far away it is, and how far above the middle it looks. */
  fit: [distance: number, lift: number] | null;
}
export interface Camera extends CameraState {
  zoom: number;
  /** Radians per second, from a hand that let go while moving. */
  spin: number;
  tilt: number;
}

export const createCamera = (isStill: boolean): Camera => ({
  yaw: isStill ? RESTING_YAW : RESTING_YAW - STARTS_BEFORE,
  pitch: 0.42,
  radius: 0,
  center: null,
  fit: null,
  zoom: 1,
  spin: 0,
  tilt: 0,
});

/** Places on the edge of a round slice: top, middle or bottom of it, and the sine and cosine of the way round. */
const AROUND = [
  [1, 0],
  [-1, 0],
  [0, Math.PI],
  [1, Math.PI],
  [0, Math.PI / 2],
  [0, Math.PI / 4],
  [0, (-3 * Math.PI) / 4],
].map(([side, angle]) => [side, Math.sin(angle), Math.cos(angle)]);

/** The distance from which every slice fits into the picture, and the height to look at so that it stands in the middle. */
function fitTo(slices: Slice[], pitch: number, reachAcross: number, reachUp: number): [number, number] {
  const cosPitch = Math.cos(pitch);
  const sinPitch = Math.sin(pitch);
  let distance = 4;
  let lift = 0;
  for (let i = 0; i < 3; i += 1) {
    distance = 0;
    for (const [reach, middle, halfHeight] of slices) {
      for (const [side, sine, cosine] of AROUND) {
        const [x, y, z] = [reach * sine, middle + side * halfHeight, reach * cosine];
        const up = y * cosPitch - z * sinPitch - lift;
        const near = y * sinPitch + z * cosPitch;
        distance = Math.max(distance, near + Math.abs(x) / reachAcross, near + Math.abs(up) / reachUp);
      }
    }
    if (i === 2) break;
    let top = -9;
    let bottom = 9;
    for (const [reach, middle, halfHeight] of slices) {
      const [high, low] = [middle + halfHeight, middle - halfHeight];
      for (const [y, z] of [[high, -reach], [low, reach], [high, 0], [low, 0]]) {
        const share = (y * cosPitch - z * sinPitch - lift) / Math.max(0.1, distance - y * sinPitch - z * cosPitch);
        top = Math.max(top, share);
        bottom = Math.min(bottom, share);
      }
    }
    lift += ((top + bottom) / 2) * distance;
  }
  return [distance, lift];
}

/** Moves the eye and says what it sees. `pace` is the share of the way to a new view that one picture goes. */
export function aim(camera: Camera, stage: Stage, pace: number): Matrix {
  const { room, clock, isStill, width, height, shapes } = stage;
  const aspect = width / height;
  const reach = Math.tan(FIELD_OF_VIEW / 2) * 0.94;
  const hasNames = [...shapes.values()].some((shape) => shape.label && shape.kind !== "text");
  const spare = hasNames ? Math.min(0.2, ROOM_FOR_NAMES / height) : 0;
  const slices: Slice[] = room.slices.length ? room.slices : [[1.4, 0, 1]];
  const [distance, lift] = fitTo(slices, camera.pitch, reach * aspect, reach * (1 - spare));
  const goal: [number, number] = [Math.max(distance, LEAST_DISTANCE), lift + spare * reach * distance];
  // The view goes back slowly when something new needs room, and at once when somebody turns it: nothing is cut off.
  const share = Math.min(1, pace + Math.max(0, (clock - room.changedAt - 400) / 1200));
  camera.fit = !camera.fit || isStill ? goal : [mix(camera.fit[0], goal[0], share), mix(camera.fit[1], goal[1], share)];
  if (Math.abs(goal[0] - camera.fit[0]) + Math.abs(goal[1] - camera.fit[1]) > 0.004 * goal[0]) stage.wake();

  const away = camera.fit[0] / camera.zoom;
  const [cosYaw, sinYaw, cosPitch, sinPitch] = [Math.cos(camera.yaw), Math.sin(camera.yaw), Math.cos(camera.pitch), Math.sin(camera.pitch)];
  const up: Vector = [-sinYaw * sinPitch, cosPitch, -cosYaw * sinPitch];
  const back: Vector = [sinYaw * cosPitch, sinPitch, cosYaw * cosPitch];
  const upward = camera.fit[1];
  const target = mapVector(camera.center ?? room.center, (value, axis) => value + up[axis] * upward);
  stage.eye = mapVector(target, (value, axis) => value + back[axis] * away);
  const near = Math.max(0.02, away * 0.06, away - camera.radius * 4);
  const view = lookAt(stage.eye, target);
  stage.projection = multiply(perspective(FIELD_OF_VIEW, aspect, near, away + camera.radius * 12), view);
  return view;
}

/** Lets the camera follow the room of the scene. Says whether it is still on its way. */
export function followRoom(camera: Camera, { room, isStill }: Stage, share: number): boolean {
  const center = camera.center ?? room.center;
  if (Math.abs(room.radius - camera.radius) + Math.hypot(...subtract(room.center, center)) <= 0.002) return false;
  const part = isStill ? 1 : share;
  camera.radius += (room.radius - camera.radius) * part;
  camera.center = mapVector(center, (value, axis) => value + (room.center[axis] - value) * part);
  return true;
}

/** Over numbers the eye stays above the highest one: from the side its top would look cut off. */
export function lowestPitch({ shapes }: Stage): number {
  return [...shapes.values()].some(({ kind }) => kind === "bars" || kind === "land") ? 0.32 : -0.15;
}
export const tiltTo = (camera: Camera, stage: Stage, pitch: number) => {
  camera.pitch = clamp(pitch, lowestPitch(stage), HIGHEST_PITCH);
};
export const zoomTo = (camera: Camera, zoom: number) => {
  camera.zoom = clamp(zoom, 0.5, 4);
};

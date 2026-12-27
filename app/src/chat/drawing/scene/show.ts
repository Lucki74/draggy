import { ARRIVAL, isRising, rise, standWhole } from "./appearance";
import { type Camera, RESTING_YAW } from "./camera";
import { clamp, easeOut, mix } from "./numbers";
import { GLIDE } from "./placing";
import type { Stage } from "./stage";

/** The show around a scene. Lines come first and it drifts a little while it is written. When the text is complete the
 * light comes on and it makes one calm turn. Then it rests. */

const FLOOR_RUNS = 0.9;
const LIGHT_COMES = 0.8;
const LAST_TURN = 2800;
/** Radians per second, while the reply is written. */
const DRIFT = 0.075;
/** Slower than this nobody sees it move. */
const SLOWEST_DRIFT = 0.001;

/** The first part of a way that takes `rate` steps per second to become short. */
export const shareOf = (seconds: number, rate: number) => 1 - Math.exp(-seconds * rate);
const calm = (share: number) => share * share * share * (share * (6 * share - 15) + 10);

export interface Show {
  /** From 0 to 1. */
  lit: number;
  floorRun: number;
  floorLines: number;
  drift: number;
  /** Its own text is complete, though the page may go on. */
  isWhole: boolean;
  /** Somebody has taken the scene. From then on nothing turns it but them. */
  isTouched: boolean;
  isComplete(): boolean;
  complete(): void;
  /** Another copy of the scene stood here: its floor and its surfaces do not come again. */
  goOnFrom(lit: number, drift: number): void;
  /** Goes on by this many seconds and says whether anything still moves. */
  step(seconds: number): boolean;
  /** Everything as it ends. */
  settle(): void;
}

/** `lightComes` is false when the light is there at once. */
export function createShow(stage: Stage, camera: Camera, lightComes: boolean): Show {
  let goesOn = false;
  let litAt = stage.isStill ? 0 : Infinity;
  let firstYaw: number | null = null;
  const linesAtRest = () => (stage.room.standsOnFloor ? 0.5 : 0);

  const turnCamera = (seconds: number): boolean => {
    if (stage.isStill || show.isTouched) return false;
    if (litAt === Infinity) {
      // The rest of a long page would keep it drawing for minutes. So it comes to rest when nothing more is added to it.
      show.drift += ((show.isWhole ? 0 : DRIFT) - show.drift) * shareOf(seconds, 2);
      if (show.isWhole && show.drift < SLOWEST_DRIFT) return false;
      camera.yaw += show.drift * seconds;
      return true;
    }
    show.drift = 0;
    if (firstYaw === null) {
      // After a long text it has drifted round more than once. It takes the shorter way back.
      const away = camera.yaw - RESTING_YAW;
      firstYaw = camera.yaw - 2 * Math.PI * Math.round(away / (2 * Math.PI));
    }
    const share = clamp((stage.clock - litAt) / LAST_TURN);
    if (share >= 1) return false;
    camera.yaw = mix(firstYaw, RESTING_YAW, calm(share));
    return true;
  };

  const moveShapes = (seconds: number): boolean => {
    const { shapes, clock, isStill } = stage;
    let isMoving = false;
    for (const shape of shapes.values()) {
      const isChanging = shape.changedAt !== undefined && clock - shape.changedAt < GLIDE + 40;
      if (clock - shape.bornAt < ARRIVAL || isChanging) isMoving = true;
      if (!isRising(shape)) continue;
      if (isStill || goesOn) standWhole(shape);
      else rise(shape, shareOf(seconds, 4.5));
      isMoving = true;
    }
    return isMoving;
  };

  const show: Show = {
    lit: lightComes ? 0 : 1,
    floorRun: 0,
    floorLines: 1,
    drift: 0,
    isWhole: false,
    isTouched: false,
    isComplete: () => litAt !== Infinity,
    complete() {
      litAt = Math.min(litAt, stage.clock);
    },
    goOnFrom(lit, drift) {
      goesOn = true;
      Object.assign(show, { lit: lightComes ? lit : 1, drift, floorRun: 1 });
    },
    step(seconds) {
      const { isStill, clock } = stage;
      let isMoving = false;
      if (show.floorRun < 1) {
        show.floorRun = isStill ? 1 : Math.min(1, show.floorRun + seconds / FLOOR_RUNS);
        isMoving = true;
      }
      if (clock >= litAt && show.lit < 1) {
        show.lit = Math.min(1, show.lit + seconds / LIGHT_COMES);
        isMoving = true;
      }
      if (show.lit > 0.5 && Math.abs(show.floorLines - linesAtRest()) > 0.01) {
        show.floorLines += (linesAtRest() - show.floorLines) * (lightComes ? shareOf(seconds, 3) : 1);
        isMoving = true;
      }
      if (turnCamera(seconds)) isMoving = true;
      return moveShapes(seconds) || isMoving;
    },
    settle() {
      show.complete();
      show.lit = show.floorRun = 1;
      show.floorLines = linesAtRest();
      show.drift = 0;
      // Far enough that everything has arrived.
      stage.clock += 4000;
      stage.areShadowsOld = true;
      for (const shape of stage.shapes.values()) standWhole(shape);
      if (!show.isTouched && !(goesOn && firstYaw === null)) camera.yaw = RESTING_YAW;
    },
  };
  return show;
}

/** The light comes on while it is still dark, and with it everything that moves by itself. */
export const motionSpeed = (show: Show) => easeOut(show.lit);

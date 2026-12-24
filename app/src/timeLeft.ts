import { createSpeedMeter } from "./downloadSpeed";

/** Progress is watched this long before a time is told, so the first one is not a guess from one step. */
const MIN_WATCHED_MS = 2_000;
/** How much each new measurement moves the end time, so one slow or fast step does not make it jump. */
const SMOOTHING = 0.3;

export interface TimeLeft {
  /** Records how much of `total` is done at this moment. */
  sample: (done: number, total: number, now?: number) => void;
  /** Counts down between samples. Null until there is enough progress to measure, and once the time is up. */
  secondsLeft: (now?: number) => number | null;
  /** The speed the time was measured at, per second. Null until measured, and reset when the work starts again. */
  speed: () => number | null;
}

/** The time a phase still takes, at the speed it was measured going lately. */
export function createTimeLeft(): TimeLeft {
  let speed = createSpeedMeter();
  let last: { done: number; total: number } | null = null;
  let startedAt = 0;
  let endsAt: number | null = null;
  let perSecond: number | null = null;
  return {
    sample(done, total, now = Date.now()) {
      if (last && last.done === done && last.total === total) return;
      // Less done than before, or another total, is another piece of work.
      if (!last || done < last.done || total !== last.total) {
        speed = createSpeedMeter();
        startedAt = now;
        endsAt = null;
        perSecond = null;
      }
      last = { done, total };
      const { bytesPerSecond, remainingSeconds } = speed.sample(done, total, now);
      if (remainingSeconds === null || now - startedAt < MIN_WATCHED_MS) return;
      // Kept from the last measurement when this one has no rate (the work just finished).
      if (bytesPerSecond !== null) perSecond = bytesPerSecond;
      const measured = now + remainingSeconds * 1000;
      endsAt = endsAt === null || endsAt <= now ? measured : endsAt + SMOOTHING * (measured - endsAt);
    },
    secondsLeft(now = Date.now()) {
      if (endsAt === null || endsAt <= now) return null;
      return (endsAt - now) / 1000;
    },
    speed: () => perSecond,
  };
}

/** A time in steps no finer than the estimate is: seconds, then steps of 5, then minutes. */
export function timeLeftText(seconds: number | null, t: (key: string) => string): string {
  if (seconds === null) return "";
  if (seconds < 90) {
    const whole = Math.max(1, Math.round(seconds));
    return t("timeLeftSeconds").replace("{n}", String(whole < 10 ? whole : Math.round(seconds / 5) * 5));
  }
  return t("timeLeftMinutes").replace("{n}", String(Math.round(seconds / 60)));
}

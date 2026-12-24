import { useEffect, useState } from "react";

/** Calls `run` every `ms` while the window can be seen. When it comes back into view, `run` goes at once. */
export function everyVisible(run: () => void, ms: number): () => void {
  let timer: ReturnType<typeof setInterval> | undefined;
  const pause = () => {
    clearInterval(timer);
    timer = undefined;
  };
  const resume = () => {
    timer ??= setInterval(run, ms);
  };
  const onVisibility = () => {
    if (document.hidden) return pause();
    resume();
    run();
  };
  if (!document.hidden) resume();
  document.addEventListener("visibilitychange", onVisibility);
  return () => {
    pause();
    document.removeEventListener("visibilitychange", onVisibility);
  };
}

const listeners = new Set<(now: number) => void>();
let stopClock: (() => void) | undefined;

/** One timer for everything that counts seconds, so ten counters render together instead of ten times. */
export function onSecond(listener: (now: number) => void): () => void {
  listeners.add(listener);
  stopClock ??= everyVisible(() => {
    const now = Date.now();
    for (const tell of [...listeners]) tell(now);
  }, 1000);
  return () => {
    listeners.delete(listener);
    if (listeners.size > 0) return;
    stopClock?.();
    stopClock = undefined;
  };
}

/** The time, a second apart while `running`. It begins at `start`, or at the time of the first render. */
export function useNow(running: boolean, start?: number): number {
  const [now, setNow] = useState(() => start ?? Date.now());
  useEffect(() => (running ? onSecond(setNow) : undefined), [running]);
  return now;
}

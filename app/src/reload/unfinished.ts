import { useEffect, useRef } from "react";

/** What a reload would end or lose. Each part of the app that has something to lose says so here, and the reload
 * asks this one list. */
export type Unfinished =
  | "reply"
  | "apiRequest"
  | "queuedFiles"
  | "terminal"
  | "download"
  | "noLimits"
  | "talk"
  | "dictation"
  | "text"
  | "files";

interface Hold {
  /** What is unfinished right now, one entry each. */
  list: () => Unfinished[];
  /** Finds out what is unfinished where only Rust knows, before the list is read. */
  look?: () => unknown;
  /** Saves what can still be saved, before the list is read. */
  save?: () => unknown;
  /** Ends it cleanly, once the reload is certain. */
  end?: () => unknown;
}

const holds = new Set<Hold>();

/** Registers something a reload may end. Returns the call that takes it off the list. */
export function holdReload(hold: Hold): () => void {
  // Its own entry per call, so taking one off keeps another that passed the same object.
  const entry = { ...hold };
  holds.add(entry);
  return () => void holds.delete(entry);
}

/** The same for a component: `count` things of this kind, or true for one. */
export function useUnfinished(kind: Unfinished, count: boolean | number, end?: () => unknown): void {
  const latest = useRef({ count, end });
  useEffect(() => {
    latest.current = { count, end };
  });
  useEffect(
    () =>
      holdReload({
        list: () => Array<Unfinished>(Number(latest.current.count)).fill(kind),
        end: () => (latest.current.count ? latest.current.end?.() : undefined),
      }),
    [kind],
  );
}

/** Counts work as unfinished until its promise settles. */
export function whileUnfinished<Result>(kind: Unfinished, work: Promise<Result>): Promise<Result> {
  const settled = holdReload({ list: () => [kind] });
  void work.then(settled, settled);
  return work;
}

export const unfinished = (): Unfinished[] => [...holds].flatMap((hold) => hold.list());

export async function lookForUnfinished(): Promise<void> {
  await Promise.allSettled([...holds].map(async (hold) => hold.look?.()));
}

export async function saveUnfinished(): Promise<void> {
  await Promise.allSettled([...holds].map(async (hold) => hold.save?.()));
}

export async function endUnfinished(): Promise<void> {
  await Promise.allSettled([...holds].map(async (hold) => hold.end?.()));
}

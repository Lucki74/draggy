/** Starts work unless the turn was stopped, and answers `cancelled` as soon as it is. A stop leaves work already
 * under way to finish on its own; either way the listener is removed, so a long turn with many tool calls does not
 * pile up listeners on one signal. */
export async function raceAbort<T>(signal: AbortSignal, start: () => Promise<T>, cancelled: T): Promise<T> {
  if (signal.aborted) return cancelled;

  // Listening before the start, so a stop pressed while the work starts is heard too.
  let onAbort = () => {};
  const stopped = new Promise<T>((resolve) => {
    onAbort = () => resolve(cancelled);
    signal.addEventListener("abort", onAbort, { once: true });
  });

  try {
    return await Promise.race([stopped, start()]);
  } finally {
    signal.removeEventListener("abort", onAbort);
  }
}

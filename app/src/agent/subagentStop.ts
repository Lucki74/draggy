/** Child runs in flight, by the id of the step that shows them, so a card can stop its own child only. */
const running = new Map<string, AbortController>();

/** A signal for one child that also fires when the parent turn stops. Call `done` when the child ends. */
export function trackSubagent(stepId: string, parent: AbortSignal): { signal: AbortSignal; done: () => void } {
  const controller = new AbortController();
  const follow = () => controller.abort(parent.reason);
  if (parent.aborted) follow();
  else parent.addEventListener("abort", follow, { once: true });
  running.set(stepId, controller);
  return {
    signal: controller.signal,
    done: () => {
      parent.removeEventListener("abort", follow);
      running.delete(stepId);
    },
  };
}

/** Stops the child shown by `stepId` and its tools, leaving the parent turn running. False when it already ended. */
export function stopSubagent(stepId: string): boolean {
  const controller = running.get(stepId);
  if (!controller) return false;
  controller.abort();
  return true;
}

export function isSubagentRunning(stepId: string): boolean {
  return running.has(stepId);
}

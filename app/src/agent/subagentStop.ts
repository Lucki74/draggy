/** Child runs in flight, by the id of the step that shows them, so a card can stop its own child only. */
const running = new Map<string, AbortController>();
/** Messages the user sent each running child, waiting for its next model request. */
const inboxes = new Map<string, string[]>();
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((listener) => listener());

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
      if (inboxes.delete(stepId)) notify();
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

/** Queues a message for the running child shown by `stepId`. False when it already ended or the text is empty. */
export function messageSubagent(stepId: string, text: string): boolean {
  const message = text.trim();
  if (!running.has(stepId) || !message) return false;
  inboxes.set(stepId, [...(inboxes.get(stepId) ?? []), message]);
  notify();
  return true;
}

/** Hands over the child's queued messages once each, for its next model request. */
export function takeSubagentMessages(stepId: string): string[] {
  const messages = inboxes.get(stepId) ?? [];
  if (inboxes.delete(stepId)) notify();
  return messages;
}

const NONE: readonly string[] = [];

export function pendingSubagentMessages(stepId: string): readonly string[] {
  return inboxes.get(stepId) ?? NONE;
}

export function subscribeSubagentMessages(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

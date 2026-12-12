/** Child runs in flight, by the id of the step that shows them, so a card can stop its own child only. */
const running = new Map<string, AbortController>();
/** Messages the user sent each running child, waiting for its next model request. */
const inboxes = new Map<string, string[]>();
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((listener) => listener());

/** A child the app's Rust loop runs: a stop or a message goes back over IPC, and Rust says what still waits. */
interface RemoteChild {
  pending: readonly string[];
  stop: () => void;
  message: (text: string) => void;
}
/** Children of Rust turns that still take a stop or a message, by the id of the step that shows them. */
const remote = new Map<string, RemoteChild>();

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
  const child = remote.get(stepId);
  if (child) {
    child.stop();
    return true;
  }
  const controller = running.get(stepId);
  if (!controller) return false;
  controller.abort();
  return true;
}

export function isSubagentRunning(stepId: string): boolean {
  return running.has(stepId) || remote.has(stepId);
}

/** Queues a message for the running child shown by `stepId`. False when it already ended or the text is empty. */
export function messageSubagent(stepId: string, text: string): boolean {
  const message = text.trim();
  const child = remote.get(stepId);
  if (child && message) {
    child.message(message);
    return true;
  }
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
  return remote.get(stepId)?.pending ?? inboxes.get(stepId) ?? NONE;
}

/** Rust's word on the child of `stepId`: whether it still runs and the messages it has not read. An ended one is read only. */
export function syncRemoteSubagent(
  stepId: string,
  active: boolean,
  pending: readonly string[],
  calls: Pick<RemoteChild, "stop" | "message">,
) {
  if (active) remote.set(stepId, { ...calls, pending: pending.length > 0 ? pending : NONE });
  else remote.delete(stepId);
  notify();
}

/** The Rust turn ended, so none of its children takes a stop or a message any more. */
export function clearRemoteSubagents(stepIds: Iterable<string>) {
  let changed = false;
  for (const stepId of stepIds) changed = remote.delete(stepId) || changed;
  if (changed) notify();
}

export function subscribeSubagentMessages(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

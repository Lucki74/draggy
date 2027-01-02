import type { BackgroundTask, TaskEvent } from "../types";
import { logSwallow } from "../logger";
import { forgetAgentBlocks } from "../terminal/terminalBus";

/** Background tasks as the UI sees them: every chat's tasks, kept current by the events the main
 * process sends. The tail is only what the Tasks view needs for a preview; the full output stays in
 * the main process and is read with task_output. */

const MAX_TAIL_CHARS = 4000;

interface TaskState {
  tasks: BackgroundTask[];
  tails: Record<string, string>;
}

let state: TaskState = { tasks: [], tails: {} };
const listeners = new Set<() => void>();
let started = false;
let unsubscribe: (() => void) | null = null;

const publish = (next: TaskState) => {
  state = next;
  for (const listener of listeners) listener();
};

const upsert = (tasks: BackgroundTask[], task: BackgroundTask) =>
  tasks.some((one) => one.uid === task.uid) ? tasks.map((one) => (one.uid === task.uid ? task : one)) : [...tasks, task];

/** Chats deleted this session: a killed task still reports its exit, which must not bring the row back. */
const forgotten = new Set<string>();

export function applyTaskEvent(event: TaskEvent): void {
  if (forgotten.has(event.chatId)) return;
  if (event.type === "output") {
    const tail = ((state.tails[event.uid] ?? "") + event.chunk).slice(-MAX_TAIL_CHARS);
    publish({ ...state, tails: { ...state.tails, [event.uid]: tail } });
    return;
  }
  publish({ ...state, tasks: upsert(state.tasks, event.task) });
}

/** Starts listening, and loads what a chat already has running (the window may have reloaded). */
export function watchTasks(chatId?: string): void {
  const api = window.draggy?.tasks;
  if (!api) return;
  if (!started) {
    started = true;
    unsubscribe = api.onEvent(applyTaskEvent);
  }
  if (!chatId) return;
  void api
    .list(chatId)
    .then((result) => {
      // A task can end while the list is on its way, and what has ended never runs again.
      const ended = new Set(state.tasks.filter((task) => task.status !== "running").map((task) => task.uid));
      const news = (result.tasks ?? []).filter((task) => !ended.has(task.uid));
      if (news.length > 0) publish({ ...state, tasks: news.reduce(upsert, state.tasks) });
    })
    .catch((error) => logSwallow("tasks", error, "the list is filled by the next event"));
}

export function stopWatchingTasks(): void {
  unsubscribe?.();
  unsubscribe = null;
  started = false;
}

export const subscribeTasks = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

export const taskSnapshot = () => state;

export const tasksOfChat = (chatId: string | undefined) =>
  chatId ? state.tasks.filter((task) => task.chatId === chatId) : [];

export const runningOf = (tasks: BackgroundTask[]) => tasks.filter((task) => task.status === "running");

/** Failed tasks the person has not looked at yet. */
const seen = new Set<string>();

export const failedOf = (tasks: BackgroundTask[]) => tasks.filter((task) => task.status === "failed" && !seen.has(task.uid));

/** Marks a chat's failed tasks as looked at, so the chip stops showing them. */
export function acknowledgeFailed(chatId: string): void {
  for (const task of state.tasks) if (task.chatId === chatId && task.status === "failed") seen.add(task.uid);
  publish({ ...state });
}

/** Stops and drops a chat's tasks and commands when the chat is deleted: the Tasks view could no longer stop them. */
export function forgetChatTasks(chatId: string): void {
  forgotten.add(chatId);
  forgetAgentBlocks(chatId);
  publish({
    tasks: state.tasks.filter((task) => task.chatId !== chatId),
    tails: Object.fromEntries(
      Object.entries(state.tails).filter(([uid]) => !uid.startsWith(`${chatId}/`)),
    ),
  });
  const api = window.draggy?.tasks;
  if (api) void stopAndForget(api, chatId).catch((error) => logSwallow("tasks", error, "the main process drops them when the app quits"));
  void window.draggy?.commands?.resetState(chatId).catch((error) => logSwallow("tasks", error, "the saved folder is dropped when the app quits"));
}

type TaskApi = NonNullable<NonNullable<Window["draggy"]>["tasks"]>;

// The main process only forgets tasks that have ended.
async function stopAndForget(api: TaskApi, chatId: string): Promise<void> {
  const listed = await api.list(chatId);
  const running = (listed.tasks ?? []).filter((task) => task.status === "running");
  await Promise.allSettled(running.map((task) => api.stop(chatId, task.id)));
  await api.forget(chatId);
}

export function resetTaskStore(): void {
  stopWatchingTasks();
  state = { tasks: [], tails: {} };
  seen.clear();
  forgotten.clear();
}

/** Commands running in the foreground right now, newest last, so a shortcut can send the latest away. */
const foreground: string[] = [];

export const markForeground = (runId: string) => void foreground.push(runId);

export const unmarkForeground = (runId: string) => {
  const at = foreground.indexOf(runId);
  if (at >= 0) foreground.splice(at, 1);
};

export const latestForeground = () => foreground[foreground.length - 1] ?? null;

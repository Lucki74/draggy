import { useCallback, useSyncExternalStore } from "react";
import type { ChatSession, Message, SearchStep, SubagentStepState } from "../types";

/** What a stream grows between two real changes. Anything else that differs is a change the whole window shows. */
const GROWING_MESSAGE = new Set(["content", "textContent"]);
const GROWING_STEP = new Set(["content", "thoughtTime", "liveArgs", "stdout"]);

/** Whether two objects are the same apart from the growing fields; `nested` compares the ones holding steps. */
function sameApartFrom<T extends object>(before: T, after: T, growing: ReadonlySet<string>, nested: (key: string, a: unknown, b: unknown) => boolean): boolean {
  if (before === after) return true;
  const keys = new Set([...Object.keys(before), ...Object.keys(after)]);
  for (const key of keys) {
    const a = before[key as keyof T];
    const b = after[key as keyof T];
    if (a === b) continue;
    // The first characters bring a reply or a row into being, so they are not growth.
    if (growing.has(key) && Boolean(a) === Boolean(b)) continue;
    if (!nested(key, a, b)) return false;
  }
  return true;
}

function sameSteps(before: SearchStep[] | undefined, after: SearchStep[] | undefined): boolean {
  if (!before || !after || before.length !== after.length) return false;
  return before.every((step, index) =>
    sameApartFrom(step, after[index], GROWING_STEP, (key, a, b) =>
      key === "subagent" && Boolean(a) && Boolean(b) && sameApartFrom(a as SubagentStepState, b as SubagentStepState, new Set(), stepsOnly),
    ),
  );
}

const stepsOnly = (key: string, a: unknown, b: unknown) => key === "steps" && sameSteps(a as SearchStep[] | undefined, b as SearchStep[] | undefined);

/** True when a running reply only grew, so nothing outside its own row has to render again. */
export function onlyGrew(before: ChatSession, after: ChatSession): boolean {
  if (!before.isGenerating || before.messages.length !== after.messages.length) return false;
  return sameApartFrom(before, after, new Set(["updatedAt"]), (key) =>
    key === "messages" && before.messages.every((message, index) => sameApartFrom<Message>(message, after.messages[index], GROWING_MESSAGE, stepsOnly)),
  );
}

const current = new Map<string, ChatSession>();
const listeners = new Map<string, Set<() => void>>();

/** Hands the newest copy of a running chat to the rows that show it. */
export function setLiveSession(session: ChatSession): void {
  current.set(session.id, session);
  for (const listener of listeners.get(session.id) ?? []) listener();
}

/** Forgets the chats that are gone, and the idle ones the window now holds as they are. */
export function settleLiveSessions(shown: ChatSession[]): void {
  for (const [chatId, session] of current) {
    const held = shown.find((one) => one.id === chatId);
    if (!held || (held === session && !session.isGenerating)) current.delete(chatId);
  }
}

function useSubscription(chatId: string | undefined) {
  return useCallback(
    (listener: () => void) => {
      if (chatId === undefined) return () => {};
      const held = listeners.get(chatId) ?? new Set();
      listeners.set(chatId, held.add(listener));
      return () => {
        held.delete(listener);
        if (held.size === 0 && listeners.get(chatId) === held) listeners.delete(chatId);
      };
    },
    [chatId],
  );
}

/** A chat with the text its running reply has so far. */
export function useLiveSession(session: ChatSession | undefined): ChatSession | undefined {
  const read = useCallback(() => (session && current.get(session.id)) ?? session, [session]);
  return useSyncExternalStore(useSubscription(session?.id), read, read);
}

/** A message with the text it has so far. `index` is where it was last seen; without a chat it is shown as given. */
export function useLiveMessage(chatId: string | undefined, message: Message, index: number): Message {
  const read = useCallback(() => {
    const messages = chatId === undefined ? undefined : current.get(chatId)?.messages;
    if (!messages) return message;
    return messages[index]?.id === message.id ? messages[index] : (messages.find((one) => one.id === message.id) ?? message);
  }, [chatId, message, index]);
  return useSyncExternalStore(useSubscription(chatId), read, read);
}

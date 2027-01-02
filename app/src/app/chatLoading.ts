import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from "react";
import { inChatOrder } from "../agent/coreTaskManager";
import { uiText } from "../i18n";
import { logRendererEvent } from "../logger";
import { adoptLoadedMessages, isSessionSaved, loadStoredPreview, loadStoredSession, markSessionsSaved, settleSession, storageBackend, withoutMessages } from "../storage";
import type { ChatSession, Message } from "../types";

/** Chats left in memory after they leave the screen, so going back to one is instant. */
const RECENT_CHATS = 5;
/** A hidden window paints nothing, so the wait for a paint ends after this long. */
const PAINT_WAIT_MS = 400;
/** How long the turns on screen get to be drawn where the engine cannot say it is idle, as WebKit cannot. */
const DRAW_MS = 100;

export interface ChatLoading {
  /** The chat with its messages, read from disk when they are only there. Undefined when it is gone or could not be read. */
  loadChat: (chatId: string) => Promise<ChatSession | undefined>;
  /** The same for a chat on its way to the screen: `previews` has its messages until the attachments are read. */
  showChat: (chatId: string) => Promise<ChatSession | undefined>;
  /** Keeps a chat's messages in memory until the returned function is called. */
  holdChat: (chatId: string) => () => void;
  /** Marks a chat as just used, so its messages leave memory last. */
  touchChat: (chatId: string) => void;
  /** Chats shown before they are read whole, or that cannot be. They are kept out of the sessions so nothing saves them. */
  previews: ReadonlyMap<string, ChatPreview>;
}

export interface ChatPreview {
  messages: Message[];
  /** Why the rest could not be read, once that failed. */
  problem?: string;
}

const untilDrawn = () =>
  new Promise<void>((resolve) => {
    setTimeout(resolve, PAINT_WAIT_MS);
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        // The turns on screen are drawn after the first paint, and a large read would hold them up.
        if (typeof window.requestIdleCallback === "function") window.requestIdleCallback(() => resolve());
        else setTimeout(resolve, DRAW_MS);
      }),
    );
  });

/** Nothing about it is unfinished: reading it back from disk would settle, and so change, what is still going on. */
const isAtRest = (session: ChatSession) => !session.isGenerating && settleSession(session).messages === session.messages;

/** Reads the messages of a chat when they are needed, and lets go of those not used for a while. */
export function useChatLoading(
  core: boolean,
  sessionsRef: RefObject<ChatSession[]>,
  replaceSession: (before: ChatSession, after: ChatSession, grew?: boolean) => void,
  onNotRead: (reason: string) => void,
): ChatLoading {
  const reads = useRef(new Map<string, Promise<ChatSession | undefined>>());
  /** Chats being read that something other than the screen waits for. */
  const awaited = useRef(new Set<string>());
  const holds = useRef(new Map<string, number>());
  /** The chats used since the window opened whose messages may be in memory, latest first. */
  const used = useRef<string[]>([]);
  const [previews, setPreviews] = useState<ReadonlyMap<string, ChatPreview>>(new Map());

  const unloadOldest = useCallback(() => {
    if (used.current.length <= RECENT_CHATS || storageBackend().kind !== "sqlite") return;
    used.current = used.current.filter((chatId, index) => {
      if (index < RECENT_CHATS || holds.current.has(chatId)) return true;
      const session = sessionsRef.current.find((one) => one.id === chatId);
      if (!session || session.unloaded) return false;
      // Under "core" Rust wrote the transcript itself, so there is no save of the window's to wait for.
      if (!isAtRest(session) || !(core || isSessionSaved(session))) return true;
      const listed = withoutMessages(session, session.messages.length);
      markSessionsSaved([listed]);
      replaceSession(session, listed, false);
      return false;
    });
  }, [core, replaceSession, sessionsRef]);

  const touchChat = useCallback((chatId: string) => {
    if (used.current[0] === chatId) return;
    used.current = [chatId, ...used.current.filter((one) => one !== chatId)];
  }, []);

  const readChat = useCallback(
    (chatId: string, shown: boolean) => {
      const find = () => sessionsRef.current.find((session) => session.id === chatId);
      const known = find();
      if (!known?.unloaded) return Promise.resolve(known);
      if (!shown) awaited.current.add(chatId);
      const underWay = reads.current.get(chatId);
      if (underWay) return underWay;

      let previewed = false;
      const readStored = async () => {
        if (!shown) return loadStoredSession(chatId);
        const preview = await loadStoredPreview(chatId);
        if (!preview || preview.whole) return preview?.session;
        previewed = true;
        setPreviews((before) => new Map(before).set(chatId, { ...before.get(chatId), messages: preview.session.messages }));
        await untilDrawn();
        return loadStoredSession(chatId);
      };
      const read = async () => {
        const stored = await (core ? inChatOrder(chatId, readStored) : readStored());
        // Deleted or sent whole by Rust while it was read: what the window has now is the truth.
        const listed = find();
        if (!listed?.unloaded) return listed;
        if (!stored) throw new Error(uiText("databaseNoResult"));
        const loaded = { ...listed, messages: stored.messages };
        delete loaded.unloaded;
        delete loaded.messageCount;
        adoptLoadedMessages(listed, loaded);
        touchChat(chatId);
        replaceSession(listed, loaded, false);
        unloadOldest();
        return loaded;
      };
      const dropPreview = () =>
        setPreviews((before) => (before.has(chatId) ? new Map([...before].filter(([id]) => id !== chatId)) : before));
      const reading = read()
        .then((loaded) => {
          dropPreview();
          return loaded;
        })
        .catch((error: unknown) => {
          const reason = error instanceof Error ? error.message : String(error);
          logRendererEvent("storage", "ERROR", "chat not read", { reason, sessionId: chatId });
          if (!find()) dropPreview();
          else {
            // What was read stays on screen with the reason.
            setPreviews((before) => {
              const shownNow = before.get(chatId);
              return shownNow ? new Map(before).set(chatId, { ...shownNow, problem: reason }) : before;
            });
            if (!previewed || awaited.current.has(chatId)) onNotRead(reason);
          }
          return undefined;
        })
        .finally(() => {
          reads.current.delete(chatId);
          awaited.current.delete(chatId);
        });
      reads.current.set(chatId, reading);
      return reading;
    },
    [core, onNotRead, replaceSession, sessionsRef, touchChat, unloadOldest],
  );

  const loadChat = useCallback((chatId: string) => readChat(chatId, false), [readChat]);
  const showChat = useCallback((chatId: string) => readChat(chatId, true), [readChat]);

  const holdChat = useCallback(
    (chatId: string) => {
      holds.current.set(chatId, (holds.current.get(chatId) ?? 0) + 1);
      touchChat(chatId);
      return () => {
        const left = (holds.current.get(chatId) ?? 1) - 1;
        if (left > 0) return void holds.current.set(chatId, left);
        holds.current.delete(chatId);
        unloadOldest();
      };
    },
    [touchChat, unloadOldest],
  );

  return useMemo(() => ({ loadChat, showChat, holdChat, touchChat, previews }), [loadChat, showChat, holdChat, touchChat, previews]);
}

/** Keeps the messages of the chats on screen in memory, reading those that are not. */
export function useShownChats({ sessions, showChat, holdChat }: Pick<ChatLoading, "showChat" | "holdChat"> & { sessions: ChatSession[] }, shown: string[]): void {
  const held = shown.join("\n");
  const missing = sessions.filter((session) => session.unloaded && shown.includes(session.id)).map((session) => session.id).join("\n");
  useEffect(() => {
    const releases = held.split("\n").filter(Boolean).map(holdChat);
    return () => releases.forEach((release) => release());
  }, [held, holdChat]);
  useEffect(() => {
    for (const chatId of missing.split("\n").filter(Boolean)) void showChat(chatId);
  }, [missing, showChat]);
}

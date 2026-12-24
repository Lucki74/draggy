import { useCallback, useEffect, useMemo, useRef, type RefObject } from "react";
import { inChatOrder } from "../agent/coreTaskManager";
import { uiText } from "../i18n";
import { logRendererEvent } from "../logger";
import { adoptLoadedMessages, isSessionSaved, loadStoredSession, markSessionsSaved, settleSession, storageBackend, withoutMessages } from "../storage";
import type { ChatSession } from "../types";

/** Chats left in memory after they leave the screen, so going back to one is instant. */
const RECENT_CHATS = 5;

export interface ChatLoading {
  /** The chat with its messages, read from disk when they are only there. Undefined when it is gone or could not be read. */
  loadChat: (chatId: string) => Promise<ChatSession | undefined>;
  /** Keeps a chat's messages in memory until the returned function is called. */
  holdChat: (chatId: string) => () => void;
  /** Marks a chat as just used, so its messages leave memory last. */
  touchChat: (chatId: string) => void;
}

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
  const holds = useRef(new Map<string, number>());
  /** The chats used since the window opened whose messages may be in memory, latest first. */
  const used = useRef<string[]>([]);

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

  const loadChat = useCallback(
    (chatId: string) => {
      const find = () => sessionsRef.current.find((session) => session.id === chatId);
      const known = find();
      if (!known?.unloaded) return Promise.resolve(known);
      const underWay = reads.current.get(chatId);
      if (underWay) return underWay;

      const read = async () => {
        const stored = await (core ? inChatOrder(chatId, () => loadStoredSession(chatId)) : loadStoredSession(chatId));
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
      const reading = read()
        .catch((error: unknown) => {
          const reason = error instanceof Error ? error.message : String(error);
          logRendererEvent("storage", "ERROR", "chat not read", { reason, sessionId: chatId });
          if (find()) onNotRead(reason);
          return undefined;
        })
        .finally(() => reads.current.delete(chatId));
      reads.current.set(chatId, reading);
      return reading;
    },
    [core, onNotRead, replaceSession, sessionsRef, touchChat, unloadOldest],
  );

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

  return useMemo(() => ({ loadChat, holdChat, touchChat }), [loadChat, holdChat, touchChat]);
}

/** Keeps the messages of the chats on screen in memory, reading those that are not. */
export function useShownChats({ sessions, loadChat, holdChat }: Pick<ChatLoading, "loadChat" | "holdChat"> & { sessions: ChatSession[] }, shown: string[]): void {
  const held = shown.join("\n");
  const missing = sessions.filter((session) => session.unloaded && shown.includes(session.id)).map((session) => session.id).join("\n");
  useEffect(() => {
    const releases = held.split("\n").filter(Boolean).map(holdChat);
    return () => releases.forEach((release) => release());
  }, [held, holdChat]);
  useEffect(() => {
    for (const chatId of missing.split("\n").filter(Boolean)) void loadChat(chatId);
  }, [missing, loadChat]);
}

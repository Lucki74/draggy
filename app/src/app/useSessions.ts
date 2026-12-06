import { useCallback, useEffect, useRef, useState } from "react";
import { forgetChatTasks } from "../tasks/taskStore";
import type { ChatSession, MessageVersion } from "../types";
import {
  cancelSessionSave,
  clearStoredSessions,
  deleteStoredSession,
  flushSessionSaves,
  markSessionsSaved,
  migrateFromLocalStorage,
  queueSessionSave,
  storageBackend,
} from "../storage";
import { workspaceIdOf } from "../workspaces";
import { logRendererEvent, swallowed } from "../logger";

/** What is wrong with the saved conversations, said once per launch: the translation key and its values. */
export interface ChatStorageProblem {
  key: "chatsNotLoaded" | "chatNotSaved" | "chatsSetAside" | "chatsLocked" | "chatsNewerVersion" | "chatsNoAccess" | "chatsDiskFull";
  values: Record<string, string>;
}

/** The conversations and their persistence. Everything here is about state on disk; what a running
 * turn does to a conversation lives in the task manager. */
export interface SessionStore {
  sessions: ChatSession[];
  hydrated: boolean;
  storageWarning: string | null;
  setStorageWarning: (warning: string | null) => void;
  chatStorageProblem: ChatStorageProblem | null;
  dismissChatStorageProblem: () => void;
  getSession: (chatId: string) => ChatSession | undefined;
  addSession: (session: ChatSession) => void;
  updateSession: (
    chatId: string,
    updater: (session: ChatSession) => ChatSession,
  ) => void;
  patchActiveMessage: (
    chatId: string,
    patch: Partial<MessageVersion>,
    sessionPatch?: Partial<ChatSession>,
    messageId?: string,
  ) => void;
  deleteSession: (chatId: string) => void;
  clearSessions: () => void;
  /** Deletes the conversations that match, and keeps the rest. */
  deleteSessionsWhere: (matches: (session: ChatSession) => boolean) => void;
  /** Before a project is removed: hides its sessions and waits for their saves under way. Returns them. */
  forgetWorkspace: (workspaceId: string) => Promise<ChatSession[]>;
}

export function useSessions(): SessionStore {
  const [sessions, setSessions] = useState<ChatSession[]>([]);
  const [hydrated, setHydrated] = useState(false);
  const [storageWarning, setStorageWarning] = useState<string | null>(null);
  const [chatStorageProblem, setChatStorageProblem] = useState<ChatStorageProblem | null>(null);
  const warned = useRef(false);
  // Every later failure has the same cause and is in the log, so one notice is enough.
  const warnOnce = useCallback((problem: ChatStorageProblem) => {
    if (warned.current) return;
    warned.current = true;
    setChatStorageProblem(problem);
  }, []);
  const dismissChatStorageProblem = useCallback(() => setChatStorageProblem(null), []);

  const sessionsRef = useRef(sessions);

  useEffect(() => {
    sessionsRef.current = sessions;
  }, [sessions]);

  useEffect(() => {
    let cancelled = false;

    (async () => {
      const merge = await migrateFromLocalStorage();
      if (merge.error) logRendererEvent("storage", "ERROR", "chats in localStorage not merged", { reason: merge.error });
      // The database's own account of a refused open or a damaged file comes before the generic one.
      const notice = await Promise.resolve()
        .then(() => window.draggy?.db.openNotice())
        .catch(swallowed("storage", "the open notice only sharpens the message", null));
      if (notice) warnOnce(notice);
      let restored: ChatSession[] = [];
      try {
        restored = await storageBackend().loadSessions();
      } catch (error) {
        const reason = error instanceof Error ? error.message : String(error);
        logRendererEvent("storage", "ERROR", "chats not loaded", { reason });
        warnOnce({ key: "chatsNotLoaded", values: { reason } });
      }
      if (cancelled) return;

      markSessionsSaved(restored);
      sessionsRef.current = restored;
      setSessions(restored);
      setHydrated(true);
    })();

    return () => {
      cancelled = true;
    };
  }, [warnOnce]);

  const persistSession = useCallback((session: ChatSession) => {
    queueSessionSave(session, (_saved, reason) => warnOnce({ key: "chatNotSaved", values: { reason } }));
  }, [warnOnce]);

  useEffect(() => {
    const flush = () => flushSessionSaves(sessionsRef.current);
    const onUnload = () => void flush();

    // Main waits for this before it closes storage; beforeunload alone is not waited for.
    const stopQuit = window.draggy?.onBeforeQuit?.(flush);
    window.addEventListener("beforeunload", onUnload);
    return () => {
      stopQuit?.();
      window.removeEventListener("beforeunload", onUnload);
    };
  }, []);

  const getSession = useCallback(
    (chatId: string) => sessionsRef.current.find((s) => s.id === chatId),
    [],
  );

  const addSession = useCallback((session: ChatSession) => {
    // Visible to getSession at once: a run started in the same tick must find the chat.
    if (!sessionsRef.current.some((s) => s.id === session.id)) {
      sessionsRef.current = [session, ...sessionsRef.current];
      persistSession(session);
    }
    setSessions((prev) =>
      prev.some((s) => s.id === session.id) ? prev : [session, ...prev],
    );
  }, [persistSession]);

  const updateSession = useCallback(
    (chatId: string, updater: (session: ChatSession) => ChatSession) => {
      // Visible to getSession at once: a queued turn starts in the tick the reply lands, before any render.
      // Saved now, not at render, so a chat removed later in the same click is never saved again.
      const before = sessionsRef.current.find((s) => s.id === chatId);
      if (!before) return;
      const after = updater(before);
      if (after === before) return;
      sessionsRef.current = sessionsRef.current.map((s) => (s.id === chatId ? after : s));
      persistSession(after);
      setSessions((prev) => {
        const idx = prev.findIndex((s) => s.id === chatId);
        if (idx === -1) return prev;

        const updated = updater(prev[idx]);
        if (updated === prev[idx]) return prev;

        const next = prev.slice();
        next[idx] = updated;
        return next;
      });
    },
    [persistSession],
  );

  const patchActiveMessage = useCallback(
    (
      chatId: string,
      patch: Partial<MessageVersion>,
      sessionPatch?: Partial<ChatSession>,
      messageId?: string,
    ) => {
      updateSession(chatId, (s) => {
        // A turn writes the newest version of its own reply, whatever is on screen or after it.
        if (messageId !== undefined) {
          const index = s.messages.findIndex((message) => message.id === messageId);
          if (index === -1) return sessionPatch ? { ...s, ...sessionPatch } : s;
          const msgs = s.messages.slice();
          msgs[index] = { ...msgs[index], ...patch };
          return { ...s, messages: msgs, ...sessionPatch };
        }

        if (s.messages.length === 0) {
          return sessionPatch ? { ...s, ...sessionPatch } : s;
        }

        const msgs = s.messages.slice();
        const lastIdx = msgs.length - 1;
        const last = msgs[lastIdx];
        const vIdx = last.currentVersionIndex;

        if (last.versions && vIdx !== undefined && vIdx < last.versions.length) {
          const versions = last.versions.slice();
          versions[vIdx] = { ...versions[vIdx], ...patch };
          msgs[lastIdx] = { ...last, versions };
        } else {
          msgs[lastIdx] = { ...last, ...patch };
        }

        return { ...s, messages: msgs, ...sessionPatch };
      });
    },
    [updateSession],
  );

  const deleteSession = useCallback((chatId: string) => {
    forgetChatTasks(chatId);
    const removed = sessionsRef.current.find((s) => s.id === chatId);
    sessionsRef.current = sessionsRef.current.filter((s) => s.id !== chatId);
    setSessions((prev) => prev.filter((s) => s.id !== chatId));
    deleteStoredSession(chatId)
      .catch((error: unknown) => {
        // The chat is still on disk and would come back on the next launch, so it comes back now instead.
        swallowed("app", "the chat stays listed when its file could not be removed")(error);
        if (!removed || sessionsRef.current.some((s) => s.id === chatId)) return;
        sessionsRef.current = [removed, ...sessionsRef.current];
        setSessions((prev) => (prev.some((s) => s.id === chatId) ? prev : [removed, ...prev]));
      });
  }, []);

  const clearSessions = useCallback(() => {
    for (const session of sessionsRef.current) forgetChatTasks(session.id);
    sessionsRef.current = [];
    setSessions([]);
    clearStoredSessions().catch(swallowed("app", "best effort, the screen works without it"));
  }, []);

  const deleteSessionsWhere = useCallback(
    (matches: (session: ChatSession) => boolean) => {
      const doomed = sessionsRef.current.filter(matches);
      if (doomed.length === 0) return;

      if (doomed.length === sessionsRef.current.length) {
        clearSessions();
        return;
      }

      for (const session of doomed) deleteSession(session.id);
    },
    [clearSessions, deleteSession],
  );

  const forgetWorkspace = useCallback(async (workspaceId: string) => {
    const doomed = sessionsRef.current.filter((session) => workspaceIdOf(session) === workspaceId);
    sessionsRef.current = sessionsRef.current.filter((session) => workspaceIdOf(session) !== workspaceId);
    setSessions((prev) => prev.filter((session) => workspaceIdOf(session) !== workspaceId));
    // A save still queued or under way would write a removed session back.
    await Promise.all(doomed.map((session) => cancelSessionSave(session.id)));
    return doomed;
  }, []);

  return {
    sessions,
    hydrated,
    storageWarning,
    setStorageWarning,
    chatStorageProblem,
    dismissChatStorageProblem,
    getSession,
    addSession,
    updateSession,
    patchActiveMessage,
    deleteSession,
    clearSessions,
    deleteSessionsWhere,
    forgetWorkspace,
  };
}

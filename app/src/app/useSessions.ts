import { useCallback, useEffect, useRef, useState } from "react";
import { forgetChatTasks } from "../tasks/taskStore";
import { allSteps } from "../agent/allSteps";
import type { ChatSession, MessageVersion, SearchStep } from "../types";
import {
  cancelSessionSave,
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
  /** After a project is removed: the database has already deleted its sessions. */
  forgetWorkspace: (workspaceId: string) => void;
}

const isOpen = (step: SearchStep) => Boolean((step.approval && !step.answer) || (step.question && !step.reply));

function closePrompts(steps: SearchStep[]): SearchStep[] {
  return steps.map((step) => {
    if (step.subagent) step = { ...step, subagent: { ...step.subagent, steps: closePrompts(step.subagent.steps) } };
    if (!isOpen(step)) return step;
    return step.approval ? { ...step, answer: "no" } : { ...step, reply: "cancelled" };
  });
}

/** The run a prompt waited on ended with the app, so nothing can take its answer. It is closed the
 * way Stop closes it: the call refused, the question dismissed. */
function closeOpenPrompts(session: ChatSession): ChatSession {
  const last = session.messages.at(-1);
  if (!last?.steps || !allSteps(last.steps).some(isOpen)) return session;
  return { ...session, messages: [...session.messages.slice(0, -1), { ...last, steps: closePrompts(last.steps) }] };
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
        restored = (await storageBackend().loadSessions()).map(closeOpenPrompts);
      } catch (error) {
        const reason = error instanceof Error ? error.message : String(error);
        logRendererEvent("storage", "ERROR", "chats not loaded", { reason });
        warnOnce({ key: "chatsNotLoaded", values: { reason } });
      }
      if (cancelled) return;

      markSessionsSaved(restored);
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
    if (!sessionsRef.current.some((s) => s.id === session.id)) sessionsRef.current = [session, ...sessionsRef.current];
    setSessions((prev) =>
      prev.some((s) => s.id === session.id) ? prev : [session, ...prev],
    );
  }, []);

  const updateSession = useCallback(
    (chatId: string, updater: (session: ChatSession) => ChatSession) => {
      // Visible to getSession at once: a queued turn starts in the tick the reply lands, before any render.
      sessionsRef.current = sessionsRef.current.map((s) => (s.id === chatId ? updater(s) : s));
      setSessions((prev) => {
        const idx = prev.findIndex((s) => s.id === chatId);
        if (idx === -1) return prev;

        const updated = updater(prev[idx]);
        if (updated === prev[idx]) return prev;

        const next = prev.slice();
        next[idx] = updated;
        // Queued here: React runs a batched updater only at render, after this call has returned.
        persistSession(updated);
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
    cancelSessionSave(chatId);
    forgetChatTasks(chatId);
    const removed = sessionsRef.current.find((s) => s.id === chatId);
    setSessions((prev) => prev.filter((s) => s.id !== chatId));
    storageBackend()
      .deleteSession(chatId)
      .catch((error: unknown) => {
        // The chat is still on disk and would come back on the next launch, so it comes back now instead.
        swallowed("app", "the chat stays listed when its file could not be removed")(error);
        if (removed) setSessions((prev) => (prev.some((s) => s.id === chatId) ? prev : [removed, ...prev]));
      });
  }, []);

  const clearSessions = useCallback(() => {
    for (const session of sessionsRef.current) {
      cancelSessionSave(session.id);
      forgetChatTasks(session.id);
    }
    setSessions([]);
    storageBackend()
      .clearSessions()
      .catch(swallowed("app", "best effort, the screen works without it"));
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

  const forgetWorkspace = useCallback((workspaceId: string) => {
    // A save still queued would write a removed session back.
    for (const session of sessionsRef.current) {
      if (workspaceIdOf(session) === workspaceId) cancelSessionSave(session.id);
    }
    setSessions((prev) => prev.filter((session) => workspaceIdOf(session) !== workspaceId));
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

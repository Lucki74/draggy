import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { forgetChatTasks } from "../tasks/taskStore";
import { forgetOpenEdits } from "../chat/openEdits";
import { forgetFileTabs } from "./useFileTabs";
import type { ChatSession, MessageVersion } from "../types";
import {
  cancelSessionSave,
  clearStoredSessions,
  deleteStoredSession,
  deleteStoredSessions,
  flushSessionSaves,
  markSessionsSaved,
  migrateFromLocalStorage,
  queueSessionSave,
  storageBackend,
} from "../storage";
import { backendError } from "../backendErrors";
import { workspaceIdOf } from "../workspaces";
import { logRendererError, logRendererEvent, swallowed } from "../logger";
import { chatWritesSettled, inChatOrder, inOrderOfChats } from "../agent/coreTaskManager";
import type { CoreAgentEvent } from "../agent/coreBridge";
import type { ChatStateEvent } from "../types";
import { useChatLoading, type ChatLoading } from "./chatLoading";
import { onlyGrew, setLiveSession, settleLiveSessions } from "./liveSessions";
import { chatsDeleted } from "../routines/history";

/** What is wrong with the saved conversations, said once per launch: the translation key and its values. */
export interface ChatStorageProblem {
  key: "chatsNotLoaded" | "chatNotSaved" | "chatNotDeleted" | "chatsNotDeleted" | "chatNotRead" | "chatsSetAside" | "chatsSetAsideLost" | "chatsLocked" | "chatsNewerVersion" | "chatsNoAccess" | "chatsDiskFull";
  values: Record<string, string>;
}

export function storageProblemText({ key, values }: ChatStorageProblem, t: (key: string) => string): string {
  return Object.entries(values).reduce((text, [name, value]) => text.replaceAll(`{${name}}`, () => backendError(value)), t(key));
}

/** The setup shows the database's notice before its first step, so the app does not say it again after. */
let openNoticeSeen = false;
export const markOpenNoticeSeen = () => {
  openNoticeSeen = true;
};

/** The conversations and their persistence. Everything here is about state on disk; what a running
 * turn does to a conversation lives in the task manager. */
export interface SessionStore {
  sessions: ChatSession[];
  hydrated: boolean;
  storageWarning: string | null;
  setStorageWarning: React.Dispatch<React.SetStateAction<string | null>>;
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
  /** Deletes the conversations that match in one step, and keeps the rest. */
  deleteSessionsWhere: (matches: (session: ChatSession) => boolean) => void;
  /** Before a project is removed: hides its sessions and waits for their saves under way. Returns them. */
  forgetWorkspace: (workspaceId: string) => Promise<ChatSession[]>;
  /** Resolves once every change made so far is written. */
  saved: () => Promise<void>;
  /** A chat as Rust stored it under the "core" runtime, shown without being saved again. */
  applyStored: (event: ChatStateEvent) => void;
  /** What a turn Rust runs wrote into its reply, shown without being saved again. */
  applyTurnPatch: (event: CoreAgentEvent) => void;
  /** A save that failed elsewhere, said once like the window's own. */
  noteSaveFailed: (reason: string) => void;
  /** A chat Rust could not read, so it did nothing in it; said every time. */
  noteNotRead: (reason: string) => void;
  loadChat: ChatLoading["loadChat"];
  showChat: ChatLoading["showChat"];
  holdChat: ChatLoading["holdChat"];
  previews: ChatLoading["previews"];
}

/** The fields the window sets on a chat Rust owns, saved one by one; Rust writes the transcript. */
const META_FIELDS = ["title", "pinned", "workspaceId", "view", "generation", "plan"] as const;
/** What only Rust writes under the "core" runtime. */
const TRANSCRIPT_FIELDS = ["messages", "compaction", "isOutOfContext"] as const;

/** The longest a reader outside the transcript may lag behind a running reply. */
const PUBLISH_MAX_MS = 1000;

/** Fields the window keeps for itself and never stores, kept when Rust's copy of a chat arrives. */
function withWindowFields(stored: ChatSession, shown: ChatSession | undefined): ChatSession {
  return shown ? { ...stored, unread: shown.unread, dock: shown.dock } : stored;
}

/** A chat with what a turn's event wrote into its reply. */
function patched(session: ChatSession, event: CoreAgentEvent): ChatSession {
  const reply = (change: Partial<ChatSession["messages"][number]>, at = Date.now()) => {
    const index = session.messages.findIndex((message) => message.id === event.messageId);
    if (index === -1) return session;
    const messages = session.messages.slice();
    messages[index] = { ...messages[index], ...change };
    return { ...session, messages, updatedAt: at };
  };
  switch (event.type) {
    case "patch":
      return reply({ content: event.content, textContent: event.textContent, steps: event.steps });
    case "steps":
      return reply({ steps: event.steps }, session.updatedAt);
    case "metrics":
      return reply({ metrics: event.metrics }, session.updatedAt);
    case "startContext":
      return reply({ startContext: event.context }, session.updatedAt);
    case "outOfContext":
      return { ...session, isOutOfContext: event.value, outOfContextInfo: undefined };
    case "plan":
      return { ...session, plan: event.items };
    default:
      return session;
  }
}

/** `runtime` is read once, when the window loads: under "core" Rust saves each chat's transcript and queue. */
export function useSessions(runtime: "web" | "core" = "web"): SessionStore {
  const [core] = useState(runtime === "core");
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
  const publishedAt = useRef(0);
  const heldBack = useRef<ReturnType<typeof setTimeout>>(undefined);
  const dropHeldBack = useCallback(() => {
    clearTimeout(heldBack.current);
    heldBack.current = undefined;
  }, []);
  useEffect(() => dropHeldBack, [dropHeldBack]);
  /** Puts a changed chat in the list. Text a stream adds goes to its own row, and to the whole window once a second. */
  const replaceSession = useCallback((before: ChatSession, after: ChatSession, grew = onlyGrew(before, after)) => {
    sessionsRef.current = sessionsRef.current.map((session) => (session.id === after.id ? after : session));
    setLiveSession(after);
    const publish = () => {
      dropHeldBack();
      publishedAt.current = performance.now();
      setSessions(sessionsRef.current);
    };
    const wait = publishedAt.current + PUBLISH_MAX_MS - performance.now();
    if (!grew || wait <= 0) return publish();
    // A command can print its last line and go quiet, so no later change would bring that line to the window.
    heldBack.current ??= setTimeout(publish, wait);
  }, [dropHeldBack]);
  useEffect(() => settleLiveSessions(sessions), [sessions]);
  /** The revision of each chat Rust last sent, so an older write that arrives late is dropped. */
  const revisions = useRef(new Map<string, number>());
  /** Chats taken off the list here, which a late write of Rust's must not bring back. */
  const deletedIds = useRef(new Set<string>());

  useEffect(() => {
    let cancelled = false;

    (async () => {
      const merge = await migrateFromLocalStorage();
      if (merge.error) logRendererEvent("storage", "ERROR", "chats in localStorage not merged", { reason: merge.error });
      // The database's own account of a refused open or a damaged file comes before the generic one.
      const notice = await Promise.resolve()
        .then(() => (openNoticeSeen ? null : window.draggy?.db.openNotice()))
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
      // Under "core" a chat Rust sent while this loaded is newer than the stored one.
      const early = new Map(sessionsRef.current.map((session) => [session.id, session]));
      const stored = new Set(restored.map((session) => session.id));
      sessionsRef.current = core
        ? [...[...early.values()].filter((session) => !stored.has(session.id)), ...restored.map((session) => early.get(session.id) ?? session)]
        : restored;
      setSessions(sessionsRef.current);
      setHydrated(true);
    })();

    return () => {
      cancelled = true;
    };
  }, [core, warnOnce]);

  const persistSession = useCallback((session: ChatSession, streaming = false) => {
    queueSessionSave(session, (_saved, reason) => warnOnce({ key: "chatNotSaved", values: { reason } }), streaming);
  }, [warnOnce]);
  const noteSaveFailed = useCallback((reason: string) => warnOnce({ key: "chatNotSaved", values: { reason } }), [warnOnce]);
  const noteNotRead = useCallback((reason: string) => setChatStorageProblem({ key: "chatNotRead", values: { reason } }), []);

  const { loadChat, showChat, holdChat, touchChat, previews } = useChatLoading(core, sessionsRef, replaceSession, noteNotRead);

  /** Under "core": a new chat goes to Rust whole, and a change to one goes field by field. */
  const persistCore = useCallback(
    (before: ChatSession | undefined, after: ChatSession) => {
      const api = window.draggy;
      if (!before) {
        void inChatOrder(after.id, () => api!.agent!.task({ type: "create", session: after }))
          .then((answer) => {
            if (!answer.notRead) return;
            // A fork of a chat Rust cannot read is never stored, so it would vanish at relaunch.
            sessionsRef.current = sessionsRef.current.filter((session) => session.id !== after.id);
            setSessions(sessionsRef.current);
            noteNotRead(answer.error ?? "");
          })
          .catch(swallowed("storage", "the main process already logged this call"));
        return;
      }
      const written = TRANSCRIPT_FIELDS.filter((field) => before[field] !== after[field]);
      // Rust is the only writer of the transcript; a window path that still writes it is a bug to find, not to save.
      if (written.length > 0) logRendererError("storage", "transcript write from the window under core", new Error("not saved"), { chatId: after.id, fields: written });
      const changed = META_FIELDS.filter((field) => before[field] !== after[field]);
      if (changed.length === 0) return;
      const patch = Object.fromEntries(changed.map((field) => [field, after[field] ?? null]));
      void inChatOrder(after.id, () => api!.chats.patchMeta(after.id, patch))
        .then((answer) => {
          if (answer && !answer.success) noteSaveFailed(answer.error ?? "");
        })
        .catch(swallowed("storage", "the main process already logged this call"));
    },
    [noteNotRead, noteSaveFailed],
  );

  // Under "core" only Rust writes a transcript, so the window waits for its own field writes and saves no chat.
  const saved = useCallback(() => (core ? chatWritesSettled() : flushSessionSaves(sessionsRef.current)), [core]);

  useEffect(() => {
    const onUnload = () => void saved();

    // Main waits for this before it closes storage; beforeunload alone is not waited for.
    const stopQuit = window.draggy?.onBeforeQuit?.(saved);
    window.addEventListener("beforeunload", onUnload);
    return () => {
      stopQuit?.();
      window.removeEventListener("beforeunload", onUnload);
    };
  }, [saved]);

  const getSession = useCallback(
    (chatId: string) => sessionsRef.current.find((s) => s.id === chatId),
    [],
  );

  const addSession = useCallback((session: ChatSession) => {
    // Visible to getSession at once: a run started in the same tick must find the chat.
    deletedIds.current.delete(session.id);
    if (!sessionsRef.current.some((s) => s.id === session.id)) {
      sessionsRef.current = [session, ...sessionsRef.current];
      // A chat put back with its messages on disk is stored already, and creating it again would empty it.
      if (core && session.unloaded) logRendererEvent("storage", "INFO", "a stored chat is listed again", { sessionId: session.id });
      else if (core) persistCore(undefined, session);
      else persistSession(session);
      if (!session.unloaded) touchChat(session.id);
      setSessions(sessionsRef.current);
    }
  }, [core, persistCore, persistSession, touchChat]);

  const updateSession = useCallback(
    function update(chatId: string, updater: (session: ChatSession) => ChatSession) {
      // Visible to getSession at once: a queued turn starts in the tick the reply lands, before any render.
      // Saved now, not at render, so a chat removed later in the same click is never saved again.
      const before = sessionsRef.current.find((s) => s.id === chatId);
      if (!before) return;
      const after = updater(before);
      if (after === before) return;
      if (after.messages !== before.messages) {
        // Written over an empty list, the change would erase the messages still on disk.
        if (before.unloaded) return void loadChat(chatId).then((loaded) => loaded && update(chatId, updater));
        touchChat(chatId);
      }
      const grew = onlyGrew(before, after);
      if (core) persistCore(before, after);
      else persistSession(after, grew);
      replaceSession(before, after, grew);
    },
    [core, loadChat, persistCore, persistSession, replaceSession, touchChat],
  );

  /** Keeps a write of Rust's unless the window already holds a newer one. */
  const fresh = useCallback((chatId: string, revision: number | undefined) => {
    if (revision === undefined) return true;
    const held = revisions.current.get(chatId);
    if (held !== undefined && revision < held) return false;
    revisions.current.set(chatId, revision);
    return true;
  }, []);

  const applyStored = useCallback(
    (event: ChatStateEvent) => {
      if (!event.session || !fresh(event.chatId, event.revision)) return;
      const shown = sessionsRef.current.find((chat) => chat.id === event.chatId);
      if (!shown && deletedIds.current.has(event.chatId)) return;
      const next = withWindowFields(event.session, shown);
      touchChat(event.chatId);
      if (shown) return replaceSession(shown, next);
      sessionsRef.current = [next, ...sessionsRef.current];
      setSessions(sessionsRef.current);
    },
    [fresh, replaceSession, touchChat],
  );

  const applyTurnPatch = useCallback(
    (event: CoreAgentEvent) => {
      if (!fresh(event.chatId, event.revision)) return;
      const shown = sessionsRef.current.find((chat) => chat.id === event.chatId);
      if (!shown) return;
      const next = patched(shown, event);
      if (next === shown) return;
      replaceSession(shown, next);
    },
    [fresh, replaceSession],
  );

  const patchActiveMessage = useCallback(
    function patchMessage(
      chatId: string,
      patch: Partial<MessageVersion>,
      sessionPatch?: Partial<ChatSession>,
      messageId?: string,
    ) {
      if (getSession(chatId)?.unloaded) {
        void loadChat(chatId).then((loaded) => loaded && patchMessage(chatId, patch, sessionPatch, messageId));
        return;
      }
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
    [getSession, loadChat, updateSession],
  );

  /** The user asked for the delete, so each failure is said, not only the first. */
  const noteNotDeleted = useCallback((key: "chatNotDeleted" | "chatsNotDeleted", error: unknown) => {
    const reason = error instanceof Error ? error.message : String(error);
    logRendererEvent("storage", "ERROR", "delete failed", { reason });
    setChatStorageProblem({ key, values: { reason } });
  }, []);

  const deleteSession = useCallback((chatId: string) => {
    forgetChatTasks(chatId);
    forgetOpenEdits(chatId);
    forgetFileTabs(`chat:${chatId}`);
    deletedIds.current.add(chatId);
    const removed = sessionsRef.current.find((s) => s.id === chatId);
    sessionsRef.current = sessionsRef.current.filter((s) => s.id !== chatId);
    setSessions(sessionsRef.current);
    // Under "core" the delete follows the chat's commands to Rust, so a create or a turn sent before cannot land after.
    (core ? inChatOrder(chatId, () => deleteStoredSession(chatId)) : deleteStoredSession(chatId))
      .then(
        () => chatsDeleted([chatId]),
        (error: unknown) => {
          // The chat is still on disk and would come back on the next launch, so it comes back now instead.
          noteNotDeleted("chatNotDeleted", error);
          if (!removed || sessionsRef.current.some((session) => session.id === chatId)) return;
          sessionsRef.current = [removed, ...sessionsRef.current];
          setSessions(sessionsRef.current);
        },
      );
  }, [core, noteNotDeleted]);

  /** Lists several chats again that are still on disk. */
  const putBack = useCallback((removed: ChatSession[], error: unknown) => {
    noteNotDeleted("chatsNotDeleted", error);
    const listed = new Set(sessionsRef.current.map((session) => session.id));
    sessionsRef.current = [...sessionsRef.current, ...removed.filter((session) => !listed.has(session.id))];
    setSessions(sessionsRef.current);
  }, [noteNotDeleted]);

  const clearSessions = useCallback(() => {
    const removed = sessionsRef.current;
    for (const session of sessionsRef.current) {
      forgetChatTasks(session.id);
      forgetOpenEdits(session.id);
      forgetFileTabs(`chat:${session.id}`);
    }
    sessionsRef.current = [];
    setSessions(sessionsRef.current);
    clearStoredSessions().then(
      () => chatsDeleted(removed.map((session) => session.id)),
      (error: unknown) => putBack(removed, error),
    );
  }, [putBack]);

  const deleteSessionsWhere = useCallback(
    (matches: (session: ChatSession) => boolean) => {
      const doomed = sessionsRef.current.filter(matches);
      if (doomed.length === 0) return;

      if (doomed.length === sessionsRef.current.length) {
        clearSessions();
        return;
      }

      const ids = doomed.map((session) => session.id);
      for (const id of ids) {
        forgetChatTasks(id);
        forgetOpenEdits(id);
        forgetFileTabs(`chat:${id}`);
        deletedIds.current.add(id);
      }
      sessionsRef.current = sessionsRef.current.filter((session) => !doomed.includes(session));
      setSessions(sessionsRef.current);
      const remove = () => deleteStoredSessions(ids);
      (core ? inOrderOfChats(ids, remove) : remove()).then(
        () => chatsDeleted(ids),
        (error: unknown) => putBack(doomed, error),
      );
    },
    [clearSessions, core, putBack],
  );

  const forgetWorkspace = useCallback(async (workspaceId: string) => {
    const doomed = sessionsRef.current.filter((session) => workspaceIdOf(session) === workspaceId);
    sessionsRef.current = sessionsRef.current.filter((session) => workspaceIdOf(session) !== workspaceId);
    setSessions(sessionsRef.current);
    // A save still queued or under way would write a removed session back.
    await Promise.all(doomed.map((session) => cancelSessionSave(session.id)));
    return doomed;
  }, []);

  // The same object until something in it changes, so a callback that uses it does not re-render what it is given to.
  return useMemo(() => ({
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
    saved,
    applyStored,
    applyTurnPatch,
    noteSaveFailed,
    noteNotRead,
    loadChat,
    showChat,
    holdChat,
    previews,
  }), [
    sessions, hydrated, storageWarning, chatStorageProblem, dismissChatStorageProblem, getSession, addSession, updateSession, patchActiveMessage,
    deleteSession, clearSessions, deleteSessionsWhere, forgetWorkspace, saved, applyStored, applyTurnPatch, noteSaveFailed, noteNotRead, loadChat, showChat, holdChat, previews,
  ]);
}

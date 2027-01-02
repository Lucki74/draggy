// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { CHATS_KEY, SETTINGS_KEY, flushSessionSaves, migrateFromLocalStorage, queueSessionSave, sessionsToMerge, storageBackend } from "../storage";
import { useSessions } from "../app/useSessions";
import { onChatsDeleted } from "../routines/history";
import type { ChatSession } from "../types";

/** A built bundle can run storage.ts before the bridge installs `window.draggy`, so nothing here
 * installs it before the imports. */

const chat = (id: string, updatedAt: number, content = id): ChatSession => ({
  id,
  title: id,
  updatedAt,
  isGenerating: false,
  messages: [{ id: `${id}-m`, role: "user", content }],
});

interface FakeDb {
  stored: ChatSession[];
  saved: ChatSession[];
  imported: ChatSession[];
  importLimit: number;
  loadError: string | null;
  saveError: string | null;
  deleteError: string | null;
  notice: { key: string; values: Record<string, string> } | null;
}

function installBridge(overrides: Partial<FakeDb> = {}): FakeDb {
  const db: FakeDb = { stored: [], saved: [], imported: [], importLimit: Infinity, loadError: null, saveError: null, deleteError: null, notice: null, ...overrides };
  (window as unknown as { draggy: unknown }).draggy = {
    db: {
      loadChats: async () => (db.loadError ? { success: false, error: db.loadError } : { success: true, chats: db.stored }),
      saveChat: async (session: ChatSession) => {
        if (db.saveError) return { success: false, error: db.saveError };
        db.saved.push(session);
        return { success: true };
      },
      deleteChat: async () => (db.deleteError ? { success: false, error: db.deleteError } : { success: true }),
      deleteChats: async () => (db.deleteError ? { success: false, error: db.deleteError } : { success: true }),
      clearChats: async () => (db.deleteError ? { success: false, error: db.deleteError } : { success: true }),
      importSessions: async (sessions: ChatSession[]) => {
        const written = sessions.slice(0, db.importLimit);
        db.imported.push(...written);
        return { success: true, imported: written.length };
      },
      openNotice: async () => db.notice,
      get: async () => ({ value: "done" }),
      set: async () => ({ success: true }),
    },
  };
  return db;
}

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
  localStorage.clear();
});

describe("choosing the backend", () => {
  it("saves to the database when the bridge arrives after storage was imported", async () => {
    const db = installBridge();

    expect(storageBackend().kind).toBe("sqlite");
    queueSessionSave(chat("late", 2));
    await flushSessionSaves();

    expect(db.saved.map((session) => session.id)).toEqual(["late"]);
    expect(localStorage.getItem(CHATS_KEY)).toBeNull();
  });
});

describe("which local chats are merged", () => {
  it("takes chats the database lacks or holds an older copy of, and leaves newer and equal ones", () => {
    const local = [chat("missing", 5), chat("older-in-db", 5), chat("same", 5), chat("newer-in-db", 5)];
    const stored = [chat("older-in-db", 4), chat("same", 5), chat("newer-in-db", 6)];

    expect(sessionsToMerge(local, stored).map((session) => session.id)).toEqual(["missing", "older-in-db"]);
  });
});

describe("merging chats left in localStorage", () => {
  const leaveLocally = (sessions: ChatSession[]) => localStorage.setItem(CHATS_KEY, JSON.stringify(sessions));

  it("writes the chats due and then removes the local copy", async () => {
    const db = installBridge({ stored: [chat("b", 9, "newer in the database")] });
    leaveLocally([chat("a", 3), chat("b", 2, "older here")]);

    const report = await migrateFromLocalStorage();

    expect(report).toEqual({ ran: true, imported: 1 });
    expect(db.imported.map((session) => session.id)).toEqual(["a"]);
    expect(localStorage.getItem(CHATS_KEY)).toBeNull();
  });

  it("keeps the local copy when a chat was not written", async () => {
    const db = installBridge({ importLimit: 1 });
    leaveLocally([chat("a", 3), chat("b", 4)]);

    const report = await migrateFromLocalStorage();

    expect(report.error).toBe("1 of 2 chats were not written");
    expect(db.imported).toHaveLength(1);
    expect(localStorage.getItem(CHATS_KEY)).not.toBeNull();
  });

  it("keeps the local copy when the database cannot list its chats", async () => {
    installBridge({ loadError: "The chat database is not open." });
    leaveLocally([chat("a", 3)]);

    const report = await migrateFromLocalStorage();

    expect(report.error).toBe("The chat database is not open.");
    expect(localStorage.getItem(CHATS_KEY)).not.toBeNull();
  });

  it.each([
    ["the database cannot say whether they were moved", { success: false, error: "database is locked" }, "{\"theme\":\"dark\"}"],
    ["the window's copy is damaged", { success: true, value: null }, "{\"theme\":"],
  ])("leaves the settings in the database alone when %s", async (_when, flag, local) => {
    installBridge({});
    const set = vi.fn(async (_key: string, _value: string) => ({ success: true }));
    Object.assign(window.draggy!.db, { get: async () => flag, set });
    localStorage.setItem(SETTINGS_KEY, local);

    await migrateFromLocalStorage();

    expect(set.mock.calls.filter(([key]) => key === SETTINGS_KEY)).toEqual([]);
  });

  it("retries next launch without writing again what already landed", async () => {
    const db = installBridge({ importLimit: 1 });
    leaveLocally([chat("a", 3), chat("b", 4)]);
    await migrateFromLocalStorage();

    db.stored = [...db.imported];
    db.importLimit = Infinity;
    db.imported = [];
    await migrateFromLocalStorage();

    expect(db.imported.map((session) => session.id)).toEqual(["b"]);
    expect(localStorage.getItem(CHATS_KEY)).toBeNull();
  });
});

describe("a database that cannot be used", () => {
  it("says so once, keeps new chats in memory, and writes nothing to localStorage", async () => {
    installBridge({ loadError: "The chat database is not open.", saveError: "The chat database is not open." });
    const { result } = renderHook(() => useSessions());
    await waitFor(() => expect(result.current.hydrated).toBe(true));

    expect(result.current.chatStorageProblem).toEqual({ key: "chatsNotLoaded", values: { reason: "The chat database is not open." } });

    act(() => result.current.dismissChatStorageProblem());
    act(() => {
      result.current.addSession(chat("new", 1));
      result.current.updateSession("new", (session) => ({ ...session, updatedAt: 2 }));
    });
    await act(() => flushSessionSaves());

    expect(result.current.chatStorageProblem).toBeNull();
    expect(result.current.sessions.map((session) => session.id)).toEqual(["new"]);
    expect(localStorage.getItem(CHATS_KEY)).toBeNull();
  });

  it("names the cause the database gave for not opening instead of the generic message", async () => {
    const notice = { key: "chatsNewerVersion", values: { found: "9", known: "4" } };
    installBridge({ loadError: "The chat database is not open.", notice });
    const { result } = renderHook(() => useSessions());
    await waitFor(() => expect(result.current.hydrated).toBe(true));

    expect(result.current.chatStorageProblem).toEqual(notice);
  });
});

describe("a delete the database refuses", () => {
  const listed = async () => {
    const db = installBridge({ stored: [chat("a", 2), chat("b", 1)], deleteError: "database is locked" });
    const { result } = renderHook(() => useSessions());
    await waitFor(() => expect(result.current.hydrated).toBe(true));
    return { db, result };
  };
  const ids = (sessions: ChatSession[]) => sessions.map((session) => session.id).sort();

  it("puts the chat back and says why, each time", async () => {
    const { result } = await listed();
    for (let attempt = 0; attempt < 2; attempt++) {
      await act(async () => result.current.deleteSession("a"));
      await waitFor(() => expect(result.current.chatStorageProblem).toEqual({ key: "chatNotDeleted", values: { reason: "database is locked" } }));
      expect(ids(result.current.sessions)).toEqual(["a", "b"]);
      act(() => result.current.dismissChatStorageProblem());
    }
  });

  it("puts every chat back when they could not be cleared, beside one started since", async () => {
    const { result } = await listed();
    await act(async () => {
      result.current.clearSessions();
      result.current.addSession(chat("new", 3));
    });
    await waitFor(() => expect(result.current.chatStorageProblem).toEqual({ key: "chatsNotDeleted", values: { reason: "database is locked" } }));
    expect(ids(result.current.sessions)).toEqual(["a", "b", "new"]);
  });

  it("puts all chats of one side back when they could not be deleted", async () => {
    const db = installBridge({ stored: [chat("a", 3), chat("b", 2), chat("kept", 1)], deleteError: "database is locked" });
    const { result } = renderHook(() => useSessions());
    await waitFor(() => expect(result.current.hydrated).toBe(true));
    const deleted: string[][] = [];
    const stopListening = onChatsDeleted((chatIds) => deleted.push(chatIds));
    act(() => result.current.deleteSessionsWhere((session) => session.id !== "kept"));
    expect(ids(result.current.sessions)).toEqual(["kept"]);
    await waitFor(() => expect(result.current.chatStorageProblem).toEqual({ key: "chatsNotDeleted", values: { reason: "database is locked" } }));
    expect(ids(result.current.sessions)).toEqual(["a", "b", "kept"]);

    db.deleteError = null;
    act(() => result.current.dismissChatStorageProblem());
    await act(async () => result.current.deleteSessionsWhere((session) => session.id !== "kept"));
    await act(() => flushSessionSaves());
    stopListening();
    expect(deleted).toEqual([["a", "b"]]);
    expect(ids(result.current.sessions)).toEqual(["kept"]);
    expect(result.current.chatStorageProblem).toBeNull();
  });

  it("says nothing when the chat was deleted", async () => {
    const { db, result } = await listed();
    db.deleteError = null;
    await act(async () => result.current.deleteSession("a"));
    await act(() => flushSessionSaves());
    expect(ids(result.current.sessions)).toEqual(["b"]);
    expect(result.current.chatStorageProblem).toBeNull();
  });
});

// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { useEffect, useLayoutEffect } from "react";
import { flushSessionSaves, markSessionsSaved, queueSessionSave } from "../storage";
import { useSessions } from "../app/useSessions";
import type { ChangedMessagesSave, ChatSession, Message } from "../types";
import { withChanges } from "./helpers/changedMessages";

/** Saves wait up to 700 ms, so a quit has to write the last ones itself before storage closes. */

const bridge = vi.hoisted(() => {
  const state = {
    saved: [] as ChatSession[],
    stored: [] as ChatSession[],
    hold: null as Promise<void> | null,
    /** Each write and delete as the database receives it, so a test can check their order. */
    calls: [] as string[],
    quitHandlers: new Set<() => unknown>(),
  };

  const saveChat = async (session: ChatSession) => {
    state.calls.push(`save ${session.id}`);
    if (state.hold) await state.hold;
    state.saved.push(session);
    state.calls.push(`saved ${session.id}`);
    return { success: true };
  };

  (window as unknown as { draggy: unknown }).draggy = {
    db: {
      saveChat,
      saveMessages: async (save: ChangedMessagesSave) => {
        const { id } = save.chat as ChatSession;
        const next = withChanges([...state.stored, ...state.saved].findLast((session) => session.id === id), save);
        return next ? saveChat(next) : { success: false, stale: true };
      },
      deleteChat: async (id: string) => {
        state.calls.push(`delete ${id}`);
        return { success: true };
      },
      deleteChats: async (ids: string[]) => {
        state.calls.push(`delete ${ids.join(" and ")}`);
        return { success: true };
      },
      clearChats: async () => {
        state.calls.push("clear");
        return { success: true };
      },
      loadChats: async () => ({ success: true, chats: state.stored }),
      get: async () => ({ value: "done" }),
      set: async () => ({ success: true }),
    },
    onBeforeQuit: (handler: () => unknown) => {
      state.quitHandlers.add(handler);
      return () => {
        state.quitHandlers.delete(handler);
      };
    },
  };

  return state;
});

const message = (id: string, role: Message["role"], content: string): Message => ({
  id,
  role,
  content,
});

const chat = (id: string, content: string): ChatSession => ({
  id,
  title: id,
  updatedAt: 1,
  isGenerating: false,
  messages: [message(`${id}-m`, "user", content)],
});

const savedIds = () => bridge.saved.map((session) => session.id);
const lastWords = (session: ChatSession | undefined) => session?.messages.at(-1)?.content;
const quit = () => Promise.all([...bridge.quitHandlers].map((handler) => handler()));

/** Moves the clock and lets everything it set off finish, React's renders included. */
const advance = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

let releaseHeld = () => {};

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(async () => {
  cleanup();
  vi.useRealTimers();
  // A test that failed while a save was held would otherwise hang this flush.
  releaseHeld();
  await flushSessionSaves();
  bridge.saved = [];
  bridge.stored = [];
  bridge.hold = null;
  bridge.calls = [];
});

const holdSaves = () => {
  let release = () => {};
  bridge.hold = new Promise((resolve) => (release = resolve));
  releaseHeld = () => {
    bridge.hold = null;
    release();
  };
  return releaseHeld;
};

describe("flushing the saves still waiting", () => {
  it("writes a queued save straight away, and only once", async () => {
    queueSessionSave(chat("q1", "the last reply"));

    await flushSessionSaves();
    expect(savedIds()).toEqual(["q1"]);

    vi.advanceTimersByTime(2000);
    await Promise.resolve();
    expect(savedIds()).toEqual(["q1"]);
  });

  it("keeps the queued version over a list that is a render behind", async () => {
    queueSessionSave(chat("q2", "newer"));

    await flushSessionSaves([chat("q2", "older")]);

    expect(bridge.saved).toHaveLength(1);
    expect(lastWords(bridge.saved[0])).toBe("newer");
  });

  it("leaves alone what is already on disk", async () => {
    const loaded = chat("d1", "as loaded");
    markSessionsSaved([loaded]);

    await flushSessionSaves([loaded, chat("d2", "never written")]);

    expect(savedIds()).toEqual(["d2"]);
  });

  it("waits for a write that is already on its way", async () => {
    let release = () => {};
    bridge.hold = new Promise((resolve) => (release = resolve));

    queueSessionSave(chat("w1", "in flight"));
    vi.advanceTimersByTime(700);

    let done = false;
    const flushing = flushSessionSaves().then(() => (done = true));
    for (let i = 0; i < 5; i++) await Promise.resolve();
    expect(done).toBe(false);

    release();
    await flushing;
    expect(savedIds()).toEqual(["w1"]);
  });
});

describe("saving while a reply streams", () => {
  it("writes the reply as it grows, not once per chunk", async () => {
    let content = "";
    for (let elapsed = 0; elapsed < 5000; elapsed += 100) {
      content += "word ";
      queueSessionSave(chat("s1", content));
      await vi.advanceTimersByTimeAsync(100);
    }

    expect(bridge.saved.length).toBeGreaterThanOrEqual(6);
    expect(bridge.saved.length).toBeLessThanOrEqual(8);
  });

  it("saves a reply that only gains text every half second", async () => {
    let content = "";
    for (let elapsed = 0; elapsed < 5000; elapsed += 50) {
      content += "word ";
      queueSessionSave(chat("t1", content), undefined, true);
      await vi.advanceTimersByTimeAsync(50);
      expect(content.length - (lastWords(bridge.saved.at(-1)) ?? "").length).toBeLessThanOrEqual(50);
    }
    expect(bridge.saved.length).toBeLessThanOrEqual(10);
  });

  it("waits two seconds when a long reply only gains text, and less once something else changes", async () => {
    queueSessionSave(chat("w1", "word ".repeat(14_000)), undefined, true);
    await vi.advanceTimersByTimeAsync(1900);
    expect(bridge.saved).toEqual([]);
    await vi.advanceTimersByTimeAsync(100);
    expect(bridge.saved).toHaveLength(1);

    queueSessionSave(chat("w1", "word word"), undefined, true);
    queueSessionSave(chat("w1", "word word, approve?"));
    queueSessionSave(chat("w1", "word word, approve? yes"), undefined, true);
    await vi.advanceTimersByTimeAsync(700);
    expect(bridge.saved).toHaveLength(2);
    expect(lastWords(bridge.saved.at(-1))).toBe("word word, approve? yes");
    await vi.advanceTimersByTimeAsync(5000);
    expect(bridge.saved).toHaveLength(2);
  });

  it("sends a newer version only after the older one has landed", async () => {
    const release = holdSaves();
    queueSessionSave(chat("o1", "older"));
    await vi.advanceTimersByTimeAsync(700);

    queueSessionSave(chat("o1", "newer"));
    const flushing = flushSessionSaves();
    await vi.advanceTimersByTimeAsync(0);
    expect(bridge.calls).toEqual(["save o1"]);

    release();
    await flushing;
    expect(bridge.calls).toEqual(["save o1", "saved o1", "save o1", "saved o1"]);
    expect(lastWords(bridge.saved.at(-1))).toBe("newer");
  });
});

// Two stream chunks: the first lands after a commit but before that commit's effects run, the second in an effect.
function useTwoLateChunks() {
  const store = useSessions();
  const { sessions, updateSession } = store;
  const shown = sessions.find((s) => s.id === "l1");
  useLayoutEffect(() => {
    if (shown?.isGenerating && shown.title === "l1") updateSession("l1", (s) => ({ ...s, title: "tail" }));
  });
  useEffect(() => {
    if (shown?.isGenerating) updateSession("l1", (s) => ({ ...s, isGenerating: false }));
  });
  return store;
}

describe("the conversations hook", () => {
  const reply = (id: string, content: string) => (session: ChatSession) => ({
    ...session,
    messages: [...session.messages, message(id, "assistant", content)],
  });

  it("writes the last reply when Draggy is about to quit, without waiting 700 ms", async () => {
    bridge.stored = [chat("h1", "question"), chat("h2", "untouched")];
    const { result } = renderHook(() => useSessions());
    await advance(0);
    expect(result.current.hydrated).toBe(true);

    act(() => result.current.updateSession("h1", reply("h1-r", "the last words")));
    expect(bridge.saved).toEqual([]);

    await act(quit);

    expect(savedIds()).toEqual(["h1"]);
    expect(lastWords(bridge.saved[0])).toBe("the last words");
  });

  it("writes a new chat without waiting for another change", async () => {
    const { result } = renderHook(() => useSessions());
    await advance(0);
    expect(result.current.hydrated).toBe(true);

    act(() => result.current.addSession(chat("n1", "first words")));

    await advance(700);
    expect(savedIds()).toEqual(["n1"]);
  });

  it("saves the second of two updates batched into one render", async () => {
    // React runs a batched updater only at render, which the save used to miss.
    bridge.stored = [chat("b1", "question")];
    const { result } = renderHook(() => useSessions());
    await advance(0);
    expect(result.current.hydrated).toBe(true);

    act(() => {
      result.current.updateSession("b1", reply("b1-a", "first"));
      result.current.updateSession("b1", reply("b1-b", "second"));
    });

    await advance(700);
    expect(bridge.saved.length).toBeGreaterThan(0);
    expect(lastWords(bridge.saved.at(-1))).toBe("second");
  });

  it("keeps an update made before React runs the effects of the last render", async () => {
    bridge.stored = [chat("l1", "question")];
    const { result } = renderHook(() => useTwoLateChunks());
    await advance(0);
    expect(result.current.hydrated).toBe(true);

    act(() => result.current.updateSession("l1", (s) => ({ ...s, isGenerating: true })));
    await act(() => flushSessionSaves());

    expect(result.current.sessions[0]).toMatchObject({ title: "tail", isGenerating: false });
    expect(bridge.saved.at(-1)?.title).toBe("tail");
  });

  it("saves the same message it shows when the update makes an id", async () => {
    bridge.stored = [chat("g1", "question")];
    const { result } = renderHook(() => useSessions());
    await advance(0);
    expect(result.current.hydrated).toBe(true);

    let made = 0;
    act(() => result.current.updateSession("g1", (s) => reply(`g1-${++made}`, "note")(s)));
    await act(() => flushSessionSaves());

    expect(bridge.saved.at(-1)?.messages.at(-1)?.id).toBe("g1-1");
    expect(result.current.sessions[0].messages.at(-1)?.id).toBe("g1-1");
  });

  it("does not write a chat again at quit once its last edit has landed", async () => {
    bridge.stored = [chat("e1", "question")];
    const { result } = renderHook(() => useSessions());
    await advance(0);
    expect(result.current.hydrated).toBe(true);

    act(() => result.current.updateSession("e1", (s) => ({ ...s, title: "renamed" })));
    await act(() => flushSessionSaves());
    bridge.calls = [];

    await act(quit);

    expect(bridge.calls).toEqual([]);
  });
});

describe("removing a chat while it is being saved", () => {
  const project = (id: string, workspaceId: string): ChatSession => ({ ...chat(id, "question"), workspaceId });

  const hydrate = async (stored: ChatSession[]) => {
    bridge.stored = stored;
    const hook = renderHook(() => useSessions());
    await advance(0);
    expect(hook.result.current.hydrated).toBe(true);
    return hook.result;
  };

  const saveInFlight = async (result: Awaited<ReturnType<typeof hydrate>>, id: string) => {
    const release = holdSaves();
    act(() => result.current.updateSession(id, (s) => ({ ...s, title: "renamed" })));
    await advance(700);
    expect(bridge.calls).toEqual([`save ${id}`]);
    return release;
  };

  it("deletes it only after the save has landed", async () => {
    const result = await hydrate([chat("x1", "question")]);
    const release = await saveInFlight(result, "x1");

    act(() => result.current.deleteSession("x1"));
    await advance(20);
    expect(bridge.calls).toEqual(["save x1"]);

    release();
    await advance(0);
    expect(bridge.calls).toEqual(["save x1", "saved x1", "delete x1"]);
  });

  it("waits for that delete when Draggy quits", async () => {
    const result = await hydrate([chat("x2", "question")]);
    const release = await saveInFlight(result, "x2");
    act(() => result.current.deleteSession("x2"));

    const quitting = quit();
    release();
    await quitting;

    expect(bridge.calls).toEqual(["save x2", "saved x2", "delete x2"]);
  });

  it("deletes one side in one step after its saves have landed, and a later save after that", async () => {
    const result = await hydrate([project("c1", "gone"), project("c2", "gone"), project("c3", "kept")]);
    const release = await saveInFlight(result, "c1");

    act(() => result.current.deleteSessionsWhere((s) => s.workspaceId === "gone"));
    expect(result.current.sessions.map((s) => s.id)).toEqual(["c3"]);
    act(() => result.current.addSession(project("c2", "gone")));
    const flushing = flushSessionSaves();
    await advance(20);
    expect(bridge.calls).toEqual(["save c1"]);

    release();
    await flushing;
    expect(bridge.calls).toEqual(["save c1", "saved c1", "delete c1 and c2", "save c2", "saved c2"]);
  });

  it("clears every chat only after the saves under way have landed", async () => {
    const result = await hydrate([chat("x3", "question")]);
    const release = await saveInFlight(result, "x3");

    act(() => result.current.clearSessions());
    await advance(20);
    expect(bridge.calls).toEqual(["save x3"]);

    release();
    await advance(0);
    expect(bridge.calls).toEqual(["save x3", "saved x3", "clear"]);
  });

  it("writes a chat started during the clear after it, so the clear cannot wipe it", async () => {
    const result = await hydrate([chat("x4", "question")]);
    const release = await saveInFlight(result, "x4");
    act(() => result.current.clearSessions());

    act(() => result.current.addSession(chat("n2", "new after the clear")));
    const flushing = flushSessionSaves();
    release();
    await flushing;

    expect(bridge.calls).toEqual(["save x4", "saved x4", "clear", "save n2", "saved n2"]);
  });

  // runs.stop ends a reply this way, and the same click then removes the chat.
  const stopReply = (s: ChatSession) => ({ ...s, isGenerating: false });

  it("sends no save after deleting a chat stopped in the same click", async () => {
    const result = await hydrate([chat("k1", "question")]);

    act(() => {
      result.current.updateSession("k1", stopReply);
      result.current.updateSession("k1", stopReply);
      result.current.deleteSession("k1");
    });
    await act(() => flushSessionSaves());

    expect(bridge.calls).toEqual(["delete k1"]);
  });

  it("sends no save after forgetting a project whose chats were stopped in the same click", async () => {
    const result = await hydrate([project("r1", "gone"), project("r2", "gone"), project("r3", "kept")]);

    let forgetting: Promise<unknown> = Promise.resolve();
    act(() => {
      result.current.updateSession("r1", stopReply);
      result.current.updateSession("r2", stopReply);
      forgetting = result.current.forgetWorkspace("gone");
    });
    await act(() => forgetting);
    bridge.calls.push("workspace:delete");
    await act(() => flushSessionSaves());

    expect(bridge.calls).toEqual(["workspace:delete"]);
  });

  it("lets a project go only after its chats' saves have landed", async () => {
    const result = await hydrate([project("p1", "proj"), project("p2", "other")]);
    const release = await saveInFlight(result, "p1");

    // AppShell removes the project from the database once this settles.
    let forgotten = false;
    let forgetting: Promise<unknown> = Promise.resolve();
    act(() => {
      forgetting = result.current.forgetWorkspace("proj").then(() => (forgotten = true));
    });
    await advance(20);
    expect(forgotten).toBe(false);
    expect(result.current.sessions.map((s) => s.id)).toEqual(["p2"]);

    release();
    await act(() => forgetting);
    expect(bridge.calls).toEqual(["save p1", "saved p1"]);
  });
});

describe("a chat that could not be saved", () => {
  it.each([
    ["the database refused it", async () => ({ success: false, error: "disk full" })],
    ["the database could not be reached", () => Promise.reject(new Error("disk full"))],
  ])("says so with the reason when %s, and is written again at quit", async (_case, answer) => {
    const db = window.draggy!.db as unknown as { saveChat: (session: ChatSession) => Promise<{ success: boolean; error?: string }> };
    const save = vi.spyOn(db, "saveChat").mockImplementation(answer);
    const { result } = renderHook(() => useSessions());
    await advance(0);
    act(() => result.current.addSession(chat("f1", "the only copy")));
    await advance(700);

    expect(save).toHaveBeenCalledTimes(1);
    expect(result.current.chatStorageProblem).toEqual({ key: "chatNotSaved", values: { reason: "disk full" } });

    save.mockRestore();
    await act(quit);
    expect(savedIds()).toEqual(["f1"]);
  });
});

it("saves the newest text of a reply without drawing the window for every piece of it", async () => {
  let draws = 0;
  const { result } = renderHook(() => {
    draws += 1;
    return useSessions();
  });
  const write = (change: Partial<ChatSession>) => act(() => result.current.updateSession("live", (session) => ({ ...session, ...change })));
  const reply = (content: string) => [message("live-r", "assistant", content)];

  await advance(0);
  expect(result.current.hydrated).toBe(true);
  act(() => result.current.addSession({ ...chat("live", ""), messages: reply("One") }));
  write({ isGenerating: true });
  const drawn = draws;
  write({ messages: reply("One two") });
  write({ messages: reply("One two three") });

  expect(draws).toBe(drawn);
  expect(lastWords(result.current.getSession("live"))).toBe("One two three");
  await act(quit);
  expect(lastWords(bridge.saved.at(-1))).toBe("One two three");

  write({ isGenerating: false });
  expect(lastWords(result.current.sessions.find((session) => session.id === "live"))).toBe("One two three");
});

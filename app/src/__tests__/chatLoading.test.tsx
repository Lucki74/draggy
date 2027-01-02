// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { useShownChats } from "../app/chatLoading";
import { useSessions } from "../app/useSessions";
import { flushSessionSaves } from "../storage";
import type { ChangedMessagesSave, ChatSession, Message } from "../types";
import { withChanges } from "./helpers/changedMessages";

/** The window lists chats without their messages, so nothing it does before reading them may lose what is on disk. */

const disk = vi.hoisted(() => {
  const state = {
    chats: new Map<string, ChatSession>(),
    reads: [] as string[],
    creates: [] as string[],
    metaPatches: [] as unknown[],
    hold: null as Promise<void> | null,
    failure: null as string | null,
    savesFail: false,
  };
  (window as unknown as { draggy: unknown }).draggy = {
    db: {
      loadChats: async () => ({ success: true, chats: [...state.chats.values()].map((chat) => ({ ...chat, messages: null, messageCount: chat.messages.length })) }),
      loadChat: async (id: string, preview: boolean) => {
        const chat = structuredClone(state.chats.get(id) ?? null);
        const large = (preview ? (chat?.messages ?? []) : []).flatMap((one) => one.attachments ?? []).filter((file) => file.content.length > 20);
        for (const file of large) file.content = "";
        state.reads.push(large.length > 0 ? `${id} preview` : id);
        if (state.hold && large.length === 0) await state.hold;
        if (state.failure && large.length === 0) return { success: false, error: state.failure };
        return { success: true, chat, attachmentsLeftOut: large.length > 0 };
      },
      saveChat: async (chat: ChatSession) => {
        state.chats.set(chat.id, structuredClone(chat));
        return { success: true };
      },
      saveMessages: async (save: ChangedMessagesSave) => {
        if (state.savesFail) return { success: false, error: "disk full" };
        const { id } = save.chat as ChatSession;
        const next = withChanges(state.chats.get(id), save);
        if (!next) return { success: false, stale: true };
        state.chats.set(id, structuredClone(next));
        return { success: true };
      },
      deleteChat: async (id: string) => {
        state.chats.delete(id);
        return { success: true };
      },
      get: async () => ({ value: "done" }),
      set: async () => ({ success: true }),
    },
    agent: {
      task: async (command: { type: string; session: ChatSession }) => {
        state.creates.push(command.session.id);
        return { success: true };
      },
    },
    chats: {
      patchMeta: async (_id: string, patch: unknown) => {
        state.metaPatches.push(patch);
        return { success: true };
      },
    },
    onBeforeQuit: () => () => {},
  };
  return state;
});

const message = (id: string, role: Message["role"], content: string): Message => ({ id, role, content });
const chat = (id: string): ChatSession => ({
  id,
  title: id,
  updatedAt: 1,
  isGenerating: false,
  messages: [message(`${id}-1`, "user", "question"), message(`${id}-2`, "assistant", "answer")],
});

beforeEach(() => {
  for (const id of ["a", "b", "c", "d", "e", "f", "g"]) disk.chats.set(id, chat(id));
});

afterEach(async () => {
  cleanup();
  await flushSessionSaves();
  disk.chats.clear();
  disk.reads = [];
  disk.creates = [];
  disk.metaPatches = [];
  disk.hold = null;
  disk.failure = null;
  disk.savesFail = false;
});

async function openStore(runtime: "web" | "core" = "web") {
  const view = renderHook(() => useSessions(runtime));
  await waitFor(() => expect(view.result.current.hydrated).toBe(true));
  const store = () => view.result.current;
  return { store, find: (id: string) => store().sessions.find((session) => session.id === id) };
}

const contents = (session: ChatSession | undefined) => session?.messages.map((one) => one.content);

function holdReads() {
  let release = () => {};
  disk.hold = new Promise((resolve) => (release = resolve));
  return () => release();
}

describe("a chat on screen with large attachments", () => {
  const picture = { name: "p.png", type: "image/png", content: `data:image/png;base64,${"A".repeat(40)}` };
  const attached = (messages: Message[] | undefined) => messages?.[0]?.attachments?.[0]?.content;

  beforeEach(() => {
    const { messages, ...rest } = chat("a");
    disk.chats.set("a", { ...rest, messages: [{ ...messages[0], attachments: [picture] }, messages[1]] });
  });

  async function openPreview(runtime: "web" | "core" = "web") {
    const release = holdReads();
    const opened = await openStore(runtime);
    let reading: Promise<ChatSession | undefined> = Promise.resolve(undefined);
    act(() => void (reading = opened.store().showChat("a")));
    await waitFor(() => expect(disk.reads).toEqual(["a preview", "a"]));
    return { ...opened, release, reading: () => reading };
  }

  it.each(["web", "core"] as const)("shows its messages before the attachments are read (%s)", async (runtime) => {
    const { store, find, release, reading } = await openPreview(runtime);
    const preview = store().previews.get("a")?.messages;
    expect(preview?.map((one) => one.content)).toEqual(["question", "answer"]);
    expect(attached(preview)).toBe("");
    expect(find("a")).toMatchObject({ unloaded: true, messages: [] });

    release();
    await act(async () => expect(attached((await reading())?.messages)).toBe(picture.content));
    expect(attached(find("a")?.messages)).toBe(picture.content);
    expect(store().previews.size).toBe(0);
  });

  it("keeps the attachments on disk when the chat changes meanwhile", async () => {
    const { store, release, reading } = await openPreview();
    act(() => store().updateSession("a", (session) => ({ ...session, title: "renamed", messages: [...session.messages, message("a-3", "user", "more")] })));
    release();
    await act(async () => void (await reading()));
    await flushSessionSaves();
    expect(contents(disk.chats.get("a"))).toEqual(["question", "answer", "more"]);
    expect(attached(disk.chats.get("a")?.messages)).toBe(picture.content);
  });

  it("stays readable with the reason when the attachments cannot be read, until they can", async () => {
    const { store, find, release, reading } = await openPreview();
    disk.failure = "disk gone";
    release();
    await act(async () => expect(await reading()).toBeUndefined());
    const shown = () => store().previews.get("a");
    expect(shown()?.messages.map((one) => one.content)).toEqual(["question", "answer"]);
    expect(shown()?.problem).toBe("disk gone");
    // The line above the composer says it, so no notice covers the text.
    expect(store().chatStorageProblem).toBeNull();
    expect(find("a")).toMatchObject({ unloaded: true, messages: [] });

    // Nothing is saved over what is on disk, and an action that needs the chat says why it did nothing.
    act(() => store().updateSession("a", (session) => ({ ...session, messages: [message("a-9", "user", "more")] })));
    await waitFor(() => expect(store().chatStorageProblem).toEqual({ key: "chatNotRead", values: { reason: "disk gone" } }));
    await flushSessionSaves();
    expect(contents(disk.chats.get("a"))).toEqual(["question", "answer"]);
    expect(attached(disk.chats.get("a")?.messages)).toBe(picture.content);
    expect(shown()?.problem).toBe("disk gone");

    disk.failure = null;
    await act(async () => void (await store().showChat("a")));
    expect(store().previews.size).toBe(0);
    expect(attached(find("a")?.messages)).toBe(picture.content);
  });

  it("tells a send that joined the read why it failed", async () => {
    const { store, release, reading } = await openPreview();
    disk.failure = "disk gone";
    const joined = store().loadChat("a");
    release();
    await act(async () => void (await Promise.all([reading(), joined])));
    expect(store().chatStorageProblem).toEqual({ key: "chatNotRead", values: { reason: "disk gone" } });
  });

  it("drops the preview of a chat deleted meanwhile", async () => {
    const { store, find, release, reading } = await openPreview();
    act(() => store().deleteSession("a"));
    release();
    await act(async () => void (await reading()));
    expect(store().previews.size).toBe(0);
    expect(find("a")).toBeUndefined();
  });

  it("is read once when nothing was left out", async () => {
    const { store, find } = await openStore();
    await act(async () => void (await store().showChat("b")));
    expect(disk.reads).toEqual(["b"]);
    expect(contents(find("b"))).toEqual(["question", "answer"]);
  });

  it("is read whole at once when it is not on screen", async () => {
    const { store } = await openStore();
    await act(async () => void (await store().loadChat("a")));
    expect(disk.reads).toEqual(["a"]);
  });
});

describe("chats listed without their messages", () => {
  it("lists every chat and reads none", async () => {
    const { store, find } = await openStore();
    expect(store().sessions).toHaveLength(7);
    expect(find("a")).toMatchObject({ unloaded: true, messageCount: 2, messages: [] });
    expect(disk.reads).toEqual([]);
  });

  it("counts a chat that has no messages as read", async () => {
    disk.chats.set("a", { ...chat("a"), messages: [] });
    const { find } = await openStore();
    expect(find("a")?.unloaded).toBeUndefined();
  });

  it("reads a chat once for everyone who asks while it is being read", async () => {
    const { store, find } = await openStore();
    await act(async () => {
      const [first, second] = await Promise.all([store().loadChat("a"), store().loadChat("a")]);
      expect(first).toBe(second);
    });
    expect(contents(find("a"))).toEqual(["question", "answer"]);
    expect(find("a")).not.toHaveProperty("unloaded");
    expect(find("a")).not.toHaveProperty("messageCount");
    expect(disk.reads).toEqual(["a"]);
  });

  it("reads the chat on screen, also when the list arrives after it was chosen", async () => {
    const view = renderHook(() => {
      const store = useSessions("web");
      useShownChats(store, ["b"]);
      return store;
    });
    await waitFor(() => expect(contents(view.result.current.sessions.find((one) => one.id === "b"))).toEqual(["question", "answer"]));
    expect(disk.reads).toEqual(["b"]);
  });

  it("keeps the messages on disk when a listed chat is renamed", async () => {
    const { store, find } = await openStore();
    act(() => store().updateSession("a", (session) => ({ ...session, title: "renamed" })));
    await flushSessionSaves();
    expect(disk.chats.get("a")).toMatchObject({ title: "renamed" });
    expect(contents(disk.chats.get("a"))).toEqual(["question", "answer"]);
    expect(disk.reads).toEqual([]);
    expect(find("a")?.unloaded).toBe(true);
    expect(disk.chats.get("a")).not.toHaveProperty("unloaded");
    expect(disk.chats.get("a")).not.toHaveProperty("messageCount");
  });

  it("keeps the messages on disk when they are not the ones that were listed", async () => {
    const { store } = await openStore();
    disk.chats.get("a")!.messages.push(message("a-3", "user", "from elsewhere"));
    act(() => store().updateSession("a", (session) => ({ ...session, title: "renamed" })));
    await flushSessionSaves();
    expect(disk.chats.get("a")?.title).toBe("renamed");
    expect(contents(disk.chats.get("a"))).toEqual(["question", "answer", "from elsewhere"]);
  });

  it("saves a rename that was waiting when the messages arrived", async () => {
    const { store, find } = await openStore();
    act(() => store().updateSession("a", (session) => ({ ...session, title: "renamed" })));
    await act(async () => void (await store().loadChat("a")));
    expect(find("a")?.title).toBe("renamed");
    await flushSessionSaves();
    expect(disk.chats.get("a")?.title).toBe("renamed");
    expect(contents(disk.chats.get("a"))).toEqual(["question", "answer"]);
  });

  it("writes that rename again at quit when its save failed", async () => {
    const { store, find } = await openStore();
    disk.savesFail = true;
    act(() => store().updateSession("a", (session) => ({ ...session, title: "renamed" })));
    await act(async () => void (await store().loadChat("a")));
    await act(async () => void (await flushSessionSaves()));
    disk.savesFail = false;
    await flushSessionSaves([find("a")!]);
    expect(disk.chats.get("a")?.title).toBe("renamed");
  });

  it("lets go of a chat renamed while it was being read", async () => {
    const { store, find } = await openStore();
    const release = holdReads();
    const reading = store().loadChat("a");
    act(() => store().updateSession("a", (session) => ({ ...session, title: "renamed" })));
    const flushed = flushSessionSaves();
    await act(async () => {
      release();
      await reading;
    });
    await flushed;
    for (const id of ["b", "c", "d", "e", "f", "g"]) await act(async () => void (await store().loadChat(id)));
    await waitFor(() => expect(find("a")?.unloaded).toBe(true));
    expect(disk.chats.get("a")).toMatchObject({ title: "renamed", messages: [{ content: "question" }, { content: "answer" }] });
  });

  it("reads the messages before adding one", async () => {
    const { store, find } = await openStore();
    act(() => store().updateSession("a", (session) => ({ ...session, messages: [...session.messages, message("a-3", "user", "more")] })));
    await waitFor(() => expect(contents(find("a"))).toEqual(["question", "answer", "more"]));
    await flushSessionSaves();
    expect(contents(disk.chats.get("a"))).toEqual(["question", "answer", "more"]);
  });

  it("reads the messages before patching one", async () => {
    const { store, find } = await openStore();
    act(() => store().patchActiveMessage("a", { content: "patched" }, undefined, "a-2"));
    await waitFor(() => expect(contents(find("a"))).toEqual(["question", "patched"]));
  });

  it("does not bring back a chat deleted while it was read", async () => {
    const { store, find } = await openStore();
    const release = holdReads();
    const reading = store().loadChat("a");
    act(() => store().deleteSession("a"));
    release();
    await act(async () => expect(await reading).toBeUndefined());
    expect(find("a")).toBeUndefined();
    expect(store().chatStorageProblem).toBeNull();
  });

  it("says so when a chat cannot be read, and reads it again the next time", async () => {
    const { store, find } = await openStore();
    disk.failure = "disk error";
    await act(async () => expect(await store().loadChat("a")).toBeUndefined());
    expect(store().chatStorageProblem).toEqual({ key: "chatNotRead", values: { reason: "disk error" } });
    expect(find("a")?.unloaded).toBe(true);
    disk.failure = null;
    await act(async () => void (await store().loadChat("a")));
    expect(contents(find("a"))).toEqual(["question", "answer"]);
  });
});

describe("chats that leave memory", () => {
  const readAll = async (store: () => ReturnType<typeof useSessions>, ids: string[]) => {
    for (const id of ids) await act(async () => void (await store().loadChat(id)));
  };

  it("lets go of the one used longest ago, and reads it again when it is opened", async () => {
    const { store, find } = await openStore();
    await readAll(store, ["a", "b", "c", "d", "e", "f"]);
    expect(find("a")).toMatchObject({ unloaded: true, messageCount: 2 });
    expect(find("b")?.unloaded).toBeUndefined();
    await readAll(store, ["a"]);
    expect(contents(find("a"))).toEqual(["question", "answer"]);
  });

  it("keeps a chat on screen until it is left", async () => {
    const { store, find } = await openStore();
    await readAll(store, ["a"]);
    const release = store().holdChat("a");
    await readAll(store, ["b", "c", "d", "e", "f"]);
    expect(find("a")?.unloaded).toBeUndefined();
    act(release);
    expect(find("a")?.unloaded).toBe(true);
  });

  it("keeps a chat whose reply is still being written", async () => {
    const { store, find } = await openStore();
    await readAll(store, ["a"]);
    act(() => store().updateSession("a", (session) => ({ ...session, isGenerating: true })));
    await flushSessionSaves();
    await readAll(store, ["b", "c", "d", "e", "f"]);
    expect(find("a")?.unloaded).toBeUndefined();
  });

  it("keeps a chat with a change that is not on disk yet", async () => {
    const { store, find } = await openStore();
    await readAll(store, ["a", "b", "c", "d", "e"]);
    act(() => store().updateSession("a", (session) => ({ ...session, title: "renamed" })));
    await readAll(store, ["f"]);
    expect(find("a")?.unloaded).toBeUndefined();
    await flushSessionSaves();
    await readAll(store, ["g"]);
    expect(find("a")).toMatchObject({ unloaded: true, title: "renamed" });
  });
});

describe("chats listed without their messages, under the core runtime", () => {
  it("sends only the changed field, and writes nothing when the messages are read", async () => {
    const { store, find } = await openStore("core");
    act(() => store().updateSession("a", (session) => ({ ...session, title: "renamed" })));
    await act(async () => void (await store().loadChat("a")));
    expect(contents(find("a"))).toEqual(["question", "answer"]);
    expect(find("a")?.title).toBe("renamed");
    expect(disk.metaPatches).toEqual([{ title: "renamed" }]);
    expect(disk.creates).toEqual([]);
  });

  it("does not create a chat again when it is put back in the list", async () => {
    const { store, find } = await openStore("core");
    const listed = find("a")!;
    act(() => store().deleteSession("a"));
    act(() => store().addSession(listed));
    await act(async () => {});
    expect(find("a")).toBe(listed);
    expect(disk.creates).toEqual([]);
  });
});

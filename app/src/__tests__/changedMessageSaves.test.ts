// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import { cancelSessionSave, flushSessionSaves, markSessionsSaved, queueSessionSave, storageBackend } from "../storage";
import type { ChangedMessagesSave, ChatSession, Message } from "../types";

/** A save sends the database the messages that changed, and the whole chat only when that is not enough. */

const saveChat = vi.fn(async (_session: ChatSession) => ({ success: true }));
const saveMessages = vi.fn(async (_save: ChangedMessagesSave): Promise<{ success: boolean; stale?: boolean; error?: string }> => ({ success: true }));
let stored: ChatSession[] = [];

const user: Message = { id: "u1", role: "user", content: "Which file sets the port?" };
const reply: Message = { id: "a1", role: "assistant", content: "It is" };
const chat = (messages: Message[], extra: Partial<ChatSession> = {}): ChatSession => ({ id: "c1", title: "Port", updatedAt: 1, isGenerating: false, messages, ...extra });

const save = async (session: ChatSession) => {
  queueSessionSave(session);
  await flushSessionSaves();
};
const lastSave = () => saveMessages.mock.lastCall?.[0];

beforeEach(async () => {
  await cancelSessionSave("c1");
  saveChat.mockClear();
  saveMessages.mockReset().mockResolvedValue({ success: true });
  (window as unknown as { draggy: unknown }).draggy = { db: { saveChat, saveMessages, loadChats: async () => ({ success: true, chats: stored }) } };
});

describe("saving what changed in a chat", () => {
  it("sends a chat whole the first time, then only what changed", async () => {
    await save(chat([user]));
    expect(saveChat).toHaveBeenCalledTimes(1);

    await save(chat([user, reply], { title: "Server port", isGenerating: true }));
    expect(saveChat).toHaveBeenCalledTimes(1);
    expect(lastSave()).toMatchObject({ chat: { id: "c1", title: "Server port" }, changed: [{ position: 1, message: reply }], count: 2, live: "a1" });
    expect(lastSave()?.chat).not.toHaveProperty("messages");
  });

  it("says when the reply is finished even if its text did not change", async () => {
    markSessionsSaved([chat([user, reply], { isGenerating: true })]);
    await save(chat([user, reply]));
    expect(lastSave()).toMatchObject({ changed: [], count: 2, live: null });
  });

  it("sends the whole chat once messages were removed or moved", async () => {
    markSessionsSaved([chat([user, reply])]);
    await save(chat([user]));
    expect(saveChat).toHaveBeenCalledTimes(1);

    await save(chat([reply, user]));
    expect(saveChat).toHaveBeenCalledTimes(2);
    expect(saveMessages).not.toHaveBeenCalled();
  });

  it("sends the whole chat when the database holds other messages", async () => {
    markSessionsSaved([chat([user])]);
    saveMessages.mockResolvedValue({ success: false, stale: true });
    await save(chat([user, reply]));
    expect(saveChat.mock.lastCall?.[0].messages).toEqual([user, reply]);
  });

  it("sends a change again after a save that failed", async () => {
    markSessionsSaved([chat([user])]);
    saveMessages.mockResolvedValueOnce({ success: false, error: "disk full" });
    await save(chat([user, reply]));
    expect(saveChat).not.toHaveBeenCalled();

    const second: Message = { id: "u2", role: "user", content: "Thanks" };
    await save(chat([user, reply, second]));
    expect(lastSave()?.changed.map(({ position }) => position)).toEqual([1, 2]);
  });

  it("writes back a reply that quitting cut short, which the load only settled in memory", async () => {
    stored = [chat([user, { ...reply, steps: [{ id: "s1", type: "search", content: "port", isComplete: false }] as unknown as Message["steps"] }])];
    const [loaded] = await storageBackend().loadSessions();
    markSessionsSaved([loaded]);

    await save({ ...loaded, messages: [...loaded.messages, { id: "u2", role: "user", content: "Go on" }] });
    expect(lastSave()?.changed.map(({ message }) => message.interrupted)).toEqual([true, undefined]);

    await save({ ...loaded, title: "Renamed", messages: [...loaded.messages, { id: "u2", role: "user", content: "Go on, please" }] });
    expect(lastSave()?.changed.map(({ position }) => position)).toEqual([2]);
  });
});

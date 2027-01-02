// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { forgetDraft, readDraft } from "../chat/composerDrafts";
import { useChatSession } from "../chat/useChatSession";
import type { AppSettings, ChatSession, Message } from "../types";

/** What is typed, dictated or attached stays with the chat it was meant for. */

const speech = vi.hoisted(() => ({ startRecording: vi.fn(), transcribe: vi.fn() }));
vi.mock("../speech", () => ({ ...speech, isSpeechSupported: () => true }));

const settings = {} as AppSettings;
const skills: [] = [];
const nothing = () => {};
const t = (key: string) => key;

let nextId = 0;
const chatWith = (messages: Message[] = [{ id: "m", role: "user", content: "Hi" } as Message]): ChatSession =>
  ({ id: `chat-${++nextId}`, title: "", messages, updatedAt: 0 }) as unknown as ChatSession;

const open = (chat: ChatSession, seedDraft?: string) =>
  renderHook(
    (props: { chat: ChatSession }) =>
      useChatSession({
        model: "",
        chat: props.chat,
        surface: "chat",
        settings,
        skills,
        seedDraft,
        onNewChat: nothing,
        onOpenSettings: nothing,
        onPatchSettings: nothing,
        t,
      }),
    { initialProps: { chat } },
  );

const textFile = (name: string) => new File(["Quarter,Total"], name, { type: "text/csv" });

/** A file whose bytes arrive when the test says so. */
function slowFile(name: string) {
  const file = textFile(name);
  let arrive = nothing;
  const bytes = new Promise<ArrayBuffer>((resolve) => (arrive = () => resolve(new TextEncoder().encode("late").buffer as ArrayBuffer)));
  Object.defineProperty(file, "arrayBuffer", { value: () => bytes });
  return { file, arrive: () => arrive() };
}

const names = (screen: ReturnType<typeof open>) => screen.result.current.attachedFiles.map((file) => file.name);

beforeEach(() => localStorage.clear());
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.clearAllMocks();
});

describe("a draft belongs to its chat", () => {
  it("so an attached file stays behind when another chat opens, and is there again on the way back", async () => {
    const [first, second] = [chatWith(), chatWith()];
    const screen = open(first);
    await act(() => screen.result.current.processFiles([textFile("sales.csv")]));

    screen.rerender({ chat: second });
    expect(names(screen)).toEqual([]);
    await act(() => screen.result.current.processFiles([textFile("notes.csv")]));
    screen.rerender({ chat: first });
    expect(names(screen)).toEqual(["sales.csv"]);
    act(() => screen.result.current.clearAttachments());
    screen.rerender({ chat: second });
    expect(names(screen)).toEqual(["notes.csv"]);
  });

  it("so an attached file is still there after Talk or the other mode took the composer away", async () => {
    const chat = chatWith();
    const before = open(chat);
    await act(() => before.result.current.processFiles([textFile("sales.csv")]));
    before.unmount();
    expect(names(open(chat))).toEqual(["sales.csv"]);
  });

  it("so text typed right before a switch is kept for both chats, also over a restart", () => {
    const [first, second] = [chatWith(), chatWith()];
    localStorage.setItem(`draft_${second.id}`, "saved earlier");
    const screen = open(first);
    act(() => screen.result.current.setInput("half a sentence"));
    screen.rerender({ chat: second });
    expect(screen.result.current.input).toBe("saved earlier");
    expect(localStorage.getItem(`draft_${first.id}`)).toBe("half a sentence");
    screen.rerender({ chat: first });
    expect(screen.result.current.input).toBe("half a sentence");
  });

  it("so typed text is saved after a pause, and a sent one is gone at once", () => {
    vi.useFakeTimers();
    const chat = chatWith();
    const screen = open(chat);
    act(() => screen.result.current.setInput("a question"));
    act(() => vi.advanceTimersByTime(300));
    expect(localStorage.getItem(`draft_${chat.id}`)).toBe("a question");
    act(() => screen.result.current.setInput(""));
    expect(localStorage.getItem(`draft_${chat.id}`)).toBeNull();
  });

  it("so words typed while a new chat's first message goes out stay in the box, and only there", () => {
    const chat = chatWith([]);
    const screen = open(chat);
    act(() => screen.result.current.setInput("and one more thing"));
    screen.rerender({ chat: { ...chat, messages: [{ id: "m", role: "user", content: "Hi" } as Message] } });
    expect(screen.result.current.input).toBe("and one more thing");
    screen.rerender({ chat: chatWith([]) });
    expect(screen.result.current.input).toBe("");
  });

  it("so a new chat's draft does not follow into another chat", () => {
    const screen = open(chatWith([]));
    act(() => screen.result.current.setInput("for later"));
    screen.rerender({ chat: chatWith() });
    expect(screen.result.current.input).toBe("");
    screen.rerender({ chat: chatWith([]) });
    expect(screen.result.current.input).toBe("for later");
  });

  it("and keeps text the storage has no room for", () => {
    const [first, second] = [chatWith(), chatWith()];
    const screen = open(first);
    const refuse = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("quota");
    });
    act(() => screen.result.current.setInput("too long to store"));
    screen.rerender({ chat: second });
    screen.rerender({ chat: first });
    expect(screen.result.current.input).toBe("too long to store");
    refuse.mockRestore();
  });

  it("and a prepared question replaces the draft of the new chat", () => {
    localStorage.setItem("draft_new_chat", "older");
    expect(open(chatWith([]), "Compare these").result.current.input).toBe("Compare these");
  });
});

describe("the draft of a deleted chat", () => {
  it("goes with it, text and files", async () => {
    const [chat, other] = [chatWith(), chatWith()];
    const screen = open(chat);
    act(() => screen.result.current.setInput("private words"));
    await act(() => screen.result.current.processFiles([textFile("sales.csv")]));
    screen.rerender({ chat: other });
    act(() => screen.result.current.setInput("kept"));
    act(() => forgetDraft(chat.id));
    expect(localStorage.getItem(`draft_${chat.id}`)).toBeNull();
    expect(readDraft(`draft_${chat.id}`)).toMatchObject({ text: "", files: [], reading: [] });
    expect(screen.result.current.input).toBe("kept");
  });

  it("is not brought back by a save, a file or a dictation that was on its way", async () => {
    vi.useFakeTimers();
    const [chat, other] = [chatWith(), chatWith()];
    const screen = open(chat);
    const { file, arrive } = slowFile("late.csv");
    const reading = screen.result.current.processFiles([file]);
    act(() => screen.result.current.setInput("private words"));
    act(() => forgetDraft(chat.id));
    screen.rerender({ chat: other });
    await act(async () => {
      vi.advanceTimersByTime(300);
      arrive();
      await reading;
    });
    expect(localStorage.getItem(`draft_${chat.id}`)).toBeNull();
    expect(readDraft(`draft_${chat.id}`)).toMatchObject({ text: "", files: [], reading: [] });
    expect(screen.result.current.notice).toBeNull();
  });

  it("can be emptied when the storage refuses", () => {
    const screen = open(chatWith());
    act(() => screen.result.current.setInput("x"));
    const refuse = vi.spyOn(Storage.prototype, "removeItem").mockImplementation(() => {
      throw new Error("denied");
    });
    act(() => screen.result.current.setInput(""));
    expect(screen.result.current.input).toBe("");
    refuse.mockRestore();
  });
});

describe("a result that takes a while goes to the chat it was started in", () => {
  it("with a file that is still being read", async () => {
    const [first, second] = [chatWith(), chatWith()];
    const screen = open(first);
    const { file, arrive } = slowFile("big.csv");
    const reading = screen.result.current.processFiles([file]);
    screen.rerender({ chat: second });
    await act(async () => {
      arrive();
      await reading;
    });
    expect(names(screen)).toEqual([]);
    expect(screen.result.current.notice).toBe("addedToEarlierChat");
    screen.rerender({ chat: first });
    expect(names(screen)).toEqual(["big.csv"]);
  });

  it("with a file read while the new chat's first message was sent", async () => {
    const chat = chatWith([]);
    const screen = open(chat);
    const { file, arrive } = slowFile("late.csv");
    const reading = screen.result.current.processFiles([file]);
    screen.rerender({ chat: { ...chat, messages: [{ id: "m", role: "user", content: "Hi" } as Message] } });
    await act(async () => {
      arrive();
      await reading;
    });
    expect(names(screen)).toEqual(["late.csv"]);
    expect(screen.result.current.notice).toBeNull();
    expect(readDraft("draft_new_chat").files).toEqual([]);
  });

  it("with a file read after the composer closed", async () => {
    const chat = chatWith();
    const before = open(chat);
    const { file, arrive } = slowFile("late.csv");
    const reading = before.result.current.processFiles([file]);
    before.unmount();
    arrive();
    await reading;
    expect(names(open(chat))).toEqual(["late.csv"]);
  });

  it("with dictated words, wherever the recording was stopped", async () => {
    const [first, second] = [chatWith(), chatWith()];
    speech.startRecording.mockResolvedValue({ analyser: null, stop: async () => new Blob(), cancel: nothing });
    speech.transcribe.mockResolvedValue("and the totals");
    const screen = open(first);
    act(() => screen.result.current.setInput("Sort by date"));
    await act(() => screen.result.current.handleMicClick());
    screen.rerender({ chat: second });
    act(() => screen.result.current.setInput("Another topic"));
    await act(() => screen.result.current.handleMicClick());
    expect(screen.result.current.input).toBe("Another topic");
    screen.rerender({ chat: first });
    expect(screen.result.current.input).toBe("Sort by date and the totals");
  });

  it("with dictated words when the microphone was unplugged in another chat", async () => {
    const [first, second] = [chatWith(), chatWith()];
    speech.startRecording.mockResolvedValue({ analyser: null, stop: async () => new Blob(), cancel: nothing });
    speech.transcribe.mockResolvedValue("and the totals");
    const screen = open(first);
    act(() => screen.result.current.setInput("Sort by date"));
    await act(() => screen.result.current.handleMicClick());
    screen.rerender({ chat: second });
    const unplug = speech.startRecording.mock.lastCall![0] as () => void;
    await act(async () => unplug());
    expect(screen.result.current.input).toBe("");
    screen.rerender({ chat: first });
    expect(screen.result.current.input).toBe("Sort by date and the totals");
  });
});

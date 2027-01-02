// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import ChatScreen from "../ChatScreen";
import { toWireMessage } from "../agent/agentLoop";
import { defaultSettings } from "../app/settings";
import { ComposerQueueContext, type ComposerQueue } from "../chat/composerQueue";
import { keepDraftFiles, MOST_SAVED_PASTE_CHARS, readDraft, updateDraft } from "../chat/composerDrafts";
import { cardText, fileNames, LONG_PASTE_CHARS, pastedFile, pastedLabel } from "../chat/pastedText";
import { QueueCard } from "../chat/QueueCard";
import { translations } from "../translations";
import type { Attachment, ChatSession, Message, QueuedMessage } from "../types";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

/** A long paste sits in the message box as a card, and the question around it stays readable. */

const t = (key: string) => translations.en[key] ?? key;
const LOG = Array.from({ length: 412 }, (_, index) => `12:00:${index} worker finished job ${index}`).join("\n");
const CARD = "Pasted text, 412 lines";
const noop = () => {};

beforeEach(() => localStorage.clear());
afterEach(() => {
  cleanup();
  for (const key of ["draft_new_chat", "draft_c1", "draft_c2"]) updateDraft(key, () => ({ text: "", files: [] }));
});

const chatWith = (messages: Message[] = [], isGenerating = false, id = "c1"): ChatSession => ({ id, title: "Chat", updatedAt: 0, isGenerating, messages });

function screenFor(chat: ChatSession, onSendMessage = noop as (content: string, files?: Attachment[]) => void) {
  return (
    <ChatScreen
      model="m"
      chat={chat}
      surface="chat"
      settings={defaultSettings}
      onPatchSettings={noop}
      onSendMessage={onSendMessage}
      onRegenerate={noop}
      onSwitchVersion={noop}
      onEditMessage={noop}
      onStopGeneration={noop}
      onContinueGeneration={noop}
      onSelectModel={noop}
      onOpenSettings={noop}
      onNewChat={noop}
    />
  );
}

const box = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: t("messageModel") });
const card = () => screen.queryByRole("button", { name: new RegExp(`^${CARD}`) });

function type(value: string, selection: [number, number] = [value.length, value.length]) {
  fireEvent.change(box(), { target: { value } });
  box().setSelectionRange(...selection);
}

/** True when the browser is left to write the paste into the box itself. */
const paste = (text: string) => fireEvent.paste(box(), { clipboardData: { items: [], getData: () => text } });

const press = (key: string, extra: object = {}) => fireEvent.keyDown(box(), { key, code: `Key${key.toUpperCase()}`, ctrlKey: true, ...extra });
const undo = () => press("z");
const redo = () => press("Z", { shiftKey: true });
/** Keys go to whatever has the focus, as they do for a person. */
const undoHere = () => fireEvent.keyDown(document.activeElement!, { key: "z", code: "KeyZ", ctrlKey: true });
const redoHere = () => fireEvent.keyDown(document.activeElement!, { key: "Z", code: "KeyZ", ctrlKey: true, shiftKey: true });

describe("a long paste", () => {
  it("becomes a card, and leaves the sentence it was pasted into alone", () => {
    render(screenFor(chatWith()));
    type("Why does  fail at noon?", [9, 9]);
    expect(paste(LOG)).toBe(false);
    expect(card()).toBeTruthy();
    expect(box().value).toBe("Why does  fail at noon?");
  });

  it("is announced to a screen reader, and so are its undo and redo", () => {
    render(screenFor(chatWith()));
    const said = () => screen.getAllByRole("status").map((status) => status.textContent);
    paste(LOG);
    expect(said()).toContain(CARD);
    undo();
    expect(said()).toContain("Pasted text removed");
    expect(said()).not.toContain(CARD);
    redo();
    expect(said()).toContain(CARD);
  });

  it("replaces the words that were selected, as any paste does", () => {
    render(screenFor(chatWith()));
    type("Explain OLD LOG please", [8, 15]);
    paste(LOG);
    expect(box().value).toBe("Explain  please");
    expect(card()).toBeTruthy();
  });

  it("is sent in full next to the question", () => {
    const send = vi.fn();
    render(screenFor(chatWith(), send));
    type("Why?");
    paste(LOG.replaceAll("\n", "\r\n"));
    fireEvent.keyDown(box(), { key: "Enter" });
    expect(send).toHaveBeenCalledTimes(1);
    const [content, files] = send.mock.calls[0];
    expect(content).toBe("Why?");
    expect(files.map((file: Attachment) => file.content)).toEqual([LOG]);
    expect(card()).toBeNull();
  });

  it("reaches the model whole, after the question", () => {
    const wire = toWireMessage({ id: "m1", role: "user", content: "Why?", attachments: [pastedFile(LOG, t)] }, false, false);
    expect(wire.content).toMatch(/^Why\?/);
    expect(wire.content).toContain(`\n${LOG}\n`);
  });

  it("opens on a click, and closes with Escape", () => {
    render(screenFor(chatWith()));
    paste(LOG);
    fireEvent.click(card()!);
    expect(within(screen.getByRole("dialog", { name: CARD })).getByLabelText(CARD, { selector: "pre" }).textContent).toBe(LOG);
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("goes back into the text at the caret", () => {
    render(screenFor(chatWith()));
    type("Read this:  Thanks.", [11, 11]);
    paste(LOG);
    fireEvent.click(screen.getByRole("button", { name: t("pastedPutBack") }));
    expect(box().value).toBe(`Read this: ${LOG} Thanks.`);
    expect(card()).toBeNull();
  });

  describe("where the browser has its editing commands", () => {
    const commands = vi.fn<(command: string, showUi?: boolean, value?: string) => boolean>();
    const run = () => commands.mock.calls.map(([command]) => command);
    beforeEach(() => {
      document.execCommand = commands;
    });
    afterEach(() => {
      commands.mockReset();
      delete (document as Partial<Document>).execCommand;
    });

    /** What browsers do with HTML in a text field: only its text stays, without the line breaks at the end. */
    const insertLikeABrowser = (command: string, _showUi?: boolean, value = "") => {
      const text = command === "insertHTML" ? new DOMParser().parseFromString(`<pre>\n${value}`, "text/html").body.textContent!.trimEnd() : value;
      box().setRangeText(text, box().selectionStart, box().selectionEnd, "end");
      return fireEvent.input(box());
    };

    it("goes back unchanged, with its markup and the line breaks at its end", () => {
      commands.mockImplementation(insertLikeABrowser);
      const text = `<b>&amp; "x"</b>\n${LOG}\n\n`;
      render(screenFor(chatWith()));
      type("Read this:  Thanks.", [11, 11]);
      paste(text);
      fireEvent.click(screen.getByRole("button", { name: t("pastedPutBack") }));
      expect(run()).toEqual(["insertText", "insertHTML"]);
      // As plain text: a tag from the clipboard must never become an element of the app.
      expect(commands).toHaveBeenLastCalledWith("insertHTML", false, expect.stringMatching(/^&lt;b&gt;&amp;amp; "x"&lt;\/b&gt;/));
      expect(box().value).toBe(`Read this: ${text} Thanks.`);
      expect(box().selectionStart).toBe(11 + text.length);
    });

    it("goes back even when the browser refuses the command", () => {
      commands.mockReturnValue(false);
      render(screenFor(chatWith()));
      paste(LOG);
      fireEvent.click(screen.getByRole("button", { name: t("pastedPutBack") }));
      expect(box().value).toBe(LOG);
    });

    it("goes back without the command when that would freeze the window", () => {
      const long = LOG.repeat(13);
      render(screenFor(chatWith()));
      paste(long);
      fireEvent.click(screen.getByRole("button", { name: t("pastedPutBack") }));
      paste(LOG);
      fireEvent.click(screen.getByRole("button", { name: t("pastedPutBack") }));
      expect(commands).not.toHaveBeenCalled();
      expect(box().value).toBe(`${long}${LOG}`);
    });

    it("leaves the key to the browser when it replaced a selection, which only the browser can bring back", () => {
      commands.mockImplementation(() => fireEvent.input(box(), { target: { value: "Explain  please" } }));
      render(screenFor(chatWith()));
      type("Explain OLD please", [8, 11]);
      paste(LOG);
      expect(undo()).toBe(true);
      expect(card()).toBeNull();
      type("Explain OLD please");
      expect(redo()).toBe(true);
      expect(card()).toBeTruthy();
      expect(run()).toEqual(["delete"]);
    });
  });

  it("is removed with one click, and typing goes on", () => {
    render(screenFor(chatWith()));
    type("Hello");
    paste(LOG);
    fireEvent.click(screen.getByRole("button", { name: t("remove") }));
    expect(card()).toBeNull();
    expect(box().value).toBe("Hello");
    expect(document.activeElement).toBe(box());
  });
});

describe("undo", () => {
  it("takes the card back, and redo brings it again", () => {
    render(screenFor(chatWith()));
    type("Look");
    paste(LOG);
    expect(undo()).toBe(false);
    expect(card()).toBeNull();
    expect(redo()).toBe(false);
    expect(card()).toBeTruthy();
    expect(box().value).toBe("Look");
  });

  it("works on a Russian keyboard, which the Linux app gives no key codes", () => {
    render(screenFor(chatWith()));
    paste(LOG);
    press("я", { code: "KeyZ", keyCode: 0 });
    expect(card()).toBeNull();
    press("Я", { code: "KeyZ", keyCode: 0, shiftKey: true });
    expect(card()).toBeTruthy();
    press("М", { code: "KeyV", keyCode: 0, shiftKey: true });
    expect(paste(LOG)).toBe(true);
  });

  it("first undoes what was typed after the paste", () => {
    render(screenFor(chatWith()));
    type("Look");
    paste(LOG);
    type("Look here");
    expect(undo()).toBe(true);
    expect(card()).toBeTruthy();
  });

  describe("once the card was opened and closed", () => {
    /** A click leaves the focus on the card, except on a Mac, where it leaves it nowhere. */
    const onCard = () => card()!.focus();
    const nowhere = () => box().blur();
    const look = (settle: () => void, close: () => void) => {
      settle();
      fireEvent.click(card()!);
      close();
      expect(screen.queryByRole("dialog")).toBeNull();
    };
    const byEscape = () => fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    const byButton = () => fireEvent.click(screen.getByRole("button", { name: t("closeDialog") }));
    beforeEach(() => {
      render(screenFor(chatWith()));
      type("When did it stop?", [4, 4]);
      paste(LOG);
    });

    it.each([
      ["with Escape", onCard, byEscape],
      ["with its button", onCard, byButton],
      ["with Escape on a Mac", nowhere, byEscape],
    ])("%s, still takes the card back and not the typed text", (_how, settle, close) => {
      look(settle, close);
      expect(undoHere()).toBe(false);
      expect(card()).toBeNull();
      expect(redoHere()).toBe(false);
      expect(card()).toBeTruthy();
      expect(box().value).toBe("When did it stop?");
    });

    it("does so after a second look too, also between undo and redo", () => {
      look(onCard, byEscape);
      look(onCard, byButton);
      undoHere();
      redoHere();
      look(onCard, byEscape);
      expect(undoHere()).toBe(false);
      expect(card()).toBeNull();
    });

    it("types on where the caret was", () => {
      look(onCard, byEscape);
      expect(document.activeElement).toBe(box());
      expect(box().selectionStart).toBe(4);
    });

  });

  describe("after a card was removed by hand", () => {
    const OTHER = LOG.replaceAll("worker", "printer");
    const cards = () => screen.queryAllByRole("button", { name: /^Pasted text, / }).map((shown) => shown.textContent!.includes("printer") ? "second" : "first");
    const removeFirst = () => fireEvent.click(screen.getAllByRole("button", { name: t("remove") })[0]);
    const sent = vi.fn();

    beforeEach(() => {
      sent.mockClear();
      render(screenFor(chatWith(), sent));
      type("Compare them");
      paste(LOG);
      paste(OTHER);
      removeFirst();
    });

    it("brings it back whole, at its old place, and redo removes it again", () => {
      expect(cards()).toEqual(["second"]);
      expect(undoHere()).toBe(false);
      expect(cards()).toEqual(["first", "second"]);
      expect(redoHere()).toBe(false);
      expect(cards()).toEqual(["second"]);
      undoHere();
      fireEvent.keyDown(box(), { key: "Enter" });
      expect(sent.mock.calls[0][1].map((file: Attachment) => file.content)).toEqual([LOG, OTHER]);
    });

    it("then goes on with the pastes before it", () => {
      undoHere();
      undoHere();
      expect(cards()).toEqual(["first"]);
      undoHere();
      expect(cards()).toEqual([]);
      expect(undoHere()).toBe(true);
      for (let presses = 0; presses < 3; presses++) redoHere();
      expect(cards()).toEqual(["second"]);
    });

    it("first undoes what was typed since", () => {
      type("Compare them now");
      expect(undoHere()).toBe(true);
      expect(cards()).toEqual(["second"]);
      type("Compare them");
      expect(undoHere()).toBe(false);
      expect(cards()).toEqual(["first", "second"]);
    });

    it("brings nothing back once the message was sent", () => {
      fireEvent.keyDown(box(), { key: "Enter" });
      type("Compare them");
      expect(undoHere()).toBe(true);
      expect(redoHere()).toBe(true);
      expect(cards()).toEqual([]);
    });
  });

  it("brings back a removed card that was pasted before a restart", () => {
    updateDraft("draft_new_chat", () => ({ text: "Look", files: [pastedFile(LOG, t)] }));
    render(screenFor(chatWith()));
    fireEvent.click(screen.getByRole("button", { name: t("remove") }));
    expect(card()).toBeNull();
    undoHere();
    expect(card()).toBeTruthy();
  });

  it("brings back a card that was put into the text, once that text is undone", () => {
    render(screenFor(chatWith()));
    type("Look");
    paste(LOG);
    fireEvent.click(screen.getByRole("button", { name: t("pastedPutBack") }));
    expect(undoHere()).toBe(true);
    type("Look");
    expect(undoHere()).toBe(false);
    expect(card()).toBeTruthy();
  });

  describe("with the focus outside the message box", () => {
    beforeEach(() => {
      render(screenFor(chatWith([{ id: "m1", role: "assistant", content: "An answer." } as Message])));
      type("Look");
      paste(LOG);
    });

    it.each([
      ["a button of its row", () => screen.getByRole("button", { name: t("composerAdd") })],
      ["its frame, where a click on a Mac leaves it", () => document.querySelector<HTMLElement>("[data-region='composer']")!],
    ])("works from %s, and types on in the message box", (_where, find) => {
      find().focus();
      expect(undoHere()).toBe(false);
      expect(card()).toBeNull();
      expect(document.activeElement).toBe(box());
      expect(redoHere()).toBe(false);
      expect(card()).toBeTruthy();
    });

    it("hands what was typed since to the browser, in the message box", () => {
      type("Look here");
      screen.getByRole("button", { name: t("composerAdd") }).focus();
      expect(undoHere()).toBe(true);
      expect(card()).toBeTruthy();
      expect(document.activeElement).toBe(box());
    });

    it("leaves the card alone while an answer is read", () => {
      document.querySelector<HTMLElement>("[data-region='transcript']")!.focus();
      expect(undoHere()).toBe(true);
      expect(card()).toBeTruthy();
      box().blur();
      expect(undoHere()).toBe(true);
      expect(card()).toBeTruthy();
    });

    it("leaves the card alone in another field, and under an open menu", () => {
      fireEvent.click(screen.getByRole("button", { name: t("composerAdd") }));
      screen.getByRole("button", { name: t("composerAdd") }).focus();
      expect(undoHere()).toBe(true);
      expect(card()).toBeTruthy();
      fireEvent.keyDown(document.activeElement!, { key: "Escape" });
      const other = document.createElement("input");
      document.querySelector("[data-region='composer'] form")!.append(other);
      other.focus();
      expect(undoHere()).toBe(true);
      expect(card()).toBeTruthy();
      other.remove();
    });
  });

  it("does not touch the card of another chat", () => {
    const hello = { id: "m1", role: "user", content: "Hi" } as Message;
    const { rerender } = render(screenFor(chatWith([hello])));
    paste(LOG);
    rerender(screenFor(chatWith([hello], false, "c2")));
    expect(undo()).toBe(true);
    rerender(screenFor(chatWith([hello])));
    expect(card()).toBeTruthy();
  });

  it("does not bring a card back into another chat", () => {
    const hello = { id: "m1", role: "user", content: "Hi" } as Message;
    const { rerender } = render(screenFor(chatWith([hello])));
    paste(LOG);
    undo();
    rerender(screenFor(chatWith([hello], false, "c2")));
    expect(redo()).toBe(true);
    expect(card()).toBeNull();
  });
});

describe("what stays text in the message box", () => {
  const stays = (typed: string, pasted: string) => {
    type(typed);
    expect(paste(pasted)).toBe(true);
    expect(screen.queryByRole("button", { name: /^Pasted text/ })).toBeNull();
  };

  it("is a short paste", () => {
    render(screenFor(chatWith()));
    stays("", "x".repeat(LONG_PASTE_CHARS - 1));
  });

  it("is a paste without formatting", () => {
    render(screenFor(chatWith()));
    press("V", { shiftKey: true });
    stays("", LOG);
    press("v");
    expect(paste(LOG)).toBe(false);
  });

  it("is code for an open fence, but not after a closed one", () => {
    render(screenFor(chatWith()));
    stays("Explain:\n```js\n", LOG);
    type("```js\na()\n```\n");
    expect(paste(LOG)).toBe(false);
  });

  it("is what a command works on", () => {
    render(screenFor(chatWith()));
    stays("/image ", "a harbour at dawn, ".repeat(200));
  });

  it("is what a project's own command works on, up to the size that reads better on a card", () => {
    const expand = (text: string) => (text.startsWith("/review ") ? "Review it" : text);
    expect(cardText("y".repeat(4000), { before: "/review ", after: "" }, expand)).toBeNull();
    expect(cardText("y".repeat(9000), { before: "/review ", after: "" }, expand)).toHaveLength(9000);
  });

  it("is text that would be taken for a binary file and never reach the model", () => {
    const keep = (text: string) => text;
    expect(cardText(`${LOG}\uFFFD`, { before: "", after: "" }, keep)).toBeNull();
    expect(cardText(`\x1b[31m${LOG}\0`, { before: "", after: "" }, keep)).toBe(`[31m${LOG}`);
  });
});

describe("a card after a restart", () => {
  it("is still in an unsent message", async () => {
    render(screenFor(chatWith()));
    type("Why?");
    paste(LOG);
    cleanup();
    vi.resetModules();
    const drafts = await import("../chat/composerDrafts");
    expect(drafts.readDraft("draft_new_chat").files.map((file) => file.content)).toEqual([LOG]);
    drafts.updateDraft("draft_new_chat", () => ({ files: [] }));
    vi.resetModules();
    expect((await import("../chat/composerDrafts")).readDraft("draft_new_chat").files).toEqual([]);
  });

  it("comes back once after a reload, in its place among the other files", async () => {
    installFakeDraggyApi();
    const kept = new Map<string, string>();
    Object.assign(window.draggy!.db!, {
      get: async (key: string) => ({ success: true, value: kept.get(key) ?? null }),
      set: async (key: string, value: string) => (kept.set(key, value), { success: true }),
    });
    const file = (name: string): Attachment => ({ name, type: "text/plain", content: name });
    // The same text pasted twice is two cards, and the second long one is more than the browser storage takes.
    const files = [file("plan.txt"), pastedFile(LOG, t), pastedFile(LOG, t), file("notes.txt")];
    updateDraft("draft_c1", () => ({ files }));
    const tooLong = pastedFile("x".repeat(MOST_SAVED_PASTE_CHARS), t);
    updateDraft("draft_c2", () => ({ files: [tooLong] }));
    expect(await keepDraftFiles()).toBe(true);
    vi.resetModules();
    const drafts = await import("../chat/composerDrafts");
    // The chat is on screen, with the cards that survive by themselves, before the rest is read.
    expect(drafts.readDraft("draft_c1").files).toHaveLength(2);
    await drafts.restoreDraftFiles();
    expect(drafts.readDraft("draft_c1").files).toEqual(files);
    expect(drafts.readDraft("draft_c2").files).toEqual([tooLong]);
    clearFakeDraggyApi();
    sessionStorage.clear();
  });

  it("comes back at the next reload when it could not be read at this one", async () => {
    installFakeDraggyApi();
    let locked = false;
    let kept = "";
    Object.assign(window.draggy!.db!, {
      get: async () => (locked ? { success: false, error: "database is locked" } : { success: true, value: kept }),
      set: async (_key: string, value: string) => ((kept = value), { success: true }),
    });
    const plan: Attachment = { name: "plan.txt", type: "text/plain", content: "plan" };
    updateDraft("draft_c1", () => ({ files: [plan] }));
    expect(await keepDraftFiles()).toBe(true);
    for (const [unread, files] of [[true, []], [false, [plan]]] as const) {
      locked = unread;
      vi.resetModules();
      const drafts = await import("../chat/composerDrafts");
      await drafts.restoreDraftFiles();
      expect(drafts.readDraft("draft_c1").files).toEqual(files);
    }
    clearFakeDraggyApi();
    sessionStorage.clear();
  });

  const pasteInto = (key: string, length: number) => updateDraft(key, () => ({ files: [pastedFile("x".repeat(length), t)] }));
  const savedCards = () => Object.keys(localStorage).filter((key) => key.endsWith("_pasted")).sort();

  it("is left out once the drafts together hold too much, and no older card comes back for it", () => {
    pasteInto("draft_c1", MOST_SAVED_PASTE_CHARS * 0.6);
    pasteInto("draft_c2", MOST_SAVED_PASTE_CHARS * 0.3);
    expect(savedCards()).toEqual(["draft_c1_pasted", "draft_c2_pasted"]);
    pasteInto("draft_c2", MOST_SAVED_PASTE_CHARS * 0.5);
    expect(savedCards()).toEqual(["draft_c1_pasted"]);
    pasteInto("draft_c1", 5000);
    pasteInto("draft_c2", MOST_SAVED_PASTE_CHARS * 0.5);
    expect(savedCards()).toEqual(["draft_c1_pasted", "draft_c2_pasted"]);
  });

  it("does not leave an older card behind when the storage refuses the new one", () => {
    pasteInto("draft_c1", 5000);
    const refuse = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("quota");
    });
    pasteInto("draft_c1", 6000);
    refuse.mockRestore();
    expect(savedCards()).toEqual([]);
    expect(readDraft("draft_c1").files[0].content).toHaveLength(6000);
  });

  it("is shown in a sent message, and opens there", async () => {
    const file = pastedFile(LOG, t);
    render(screenFor(chatWith([{ id: "m1", role: "user", content: "Why?", attachments: [JSON.parse(JSON.stringify(file))] } as Message])));
    fireEvent.click(await waitFor(() => card()!));
    expect(screen.getByRole("dialog", { name: CARD })).toBeTruthy();
    expect(screen.queryByRole("button", { name: t("pastedPutBack") })).toBeNull();
  });

  it("says only what it is while a large one is still read from disk", () => {
    expect(pastedLabel({ content: "" }, t)).toBe("Pasted text");
  });
});

describe("a card while the agent runs", () => {
  it("waits in the queue with its message, and the row names it", () => {
    const enqueue = vi.fn();
    const queue = { chatId: "c1", running: true, queue: [], enqueue, steer: vi.fn(), sendNow: vi.fn() } as unknown as ComposerQueue;
    render(<ComposerQueueContext.Provider value={queue}>{screenFor(chatWith([], true))}</ComposerQueueContext.Provider>);
    type("Also this");
    paste(LOG);
    fireEvent.keyDown(box(), { key: "Enter" });
    const [content, files] = enqueue.mock.calls[0];
    expect(content).toBe("Also this");
    expect(files.map((file: Attachment) => file.content)).toEqual([LOG]);
    cleanup();

    const waiting: QueuedMessage[] = [
      { id: "q1", content, attachments: files },
      { id: "q2", content: "", attachments: files },
      // A command from before a restart, whose files are still being read.
      { id: "q3", content: "Review the page", typedText: "/review", filesUnread: true },
    ];
    render(<QueueCard queue={waiting} editing={null} setEditing={noop} saveEdit={noop} onMove={noop} onSendNow={noop} onRemove={noop} onClear={noop} t={t} />);
    expect(screen.getAllByRole("listitem").map((row) => row.getAttribute("aria-label"))).toEqual([`1. Also this, ${CARD}`, `2. ${CARD}`, `3. /review, ${t("attachedFiles")}`]);
    expect(screen.getAllByText(CARD)).toHaveLength(2);
    expect(screen.getByText("/review")).toBeTruthy();
    expect(screen.getByText(t("attachedFiles"))).toBeTruthy();
  });

  it("names other files by their file names", () => {
    expect(fileNames([{ name: "sales.csv", type: "text/csv", content: "a" }, pastedFile("one", t)], t)).toBe("sales.csv, Pasted text, 1 line");
  });
});

// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import ChatScreen from "../ChatScreen";
import { defaultSettings } from "../app/settings";
import { forgetDraft, keepDraftFiles } from "../chat/composerDrafts";
import { ComposerQueueContext, type ComposerQueue } from "../chat/composerQueue";
import { translations } from "../translations";
import type { ChatSession } from "../types";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

/** A file shows from the drop on, and a message sent before it is read waits for it. */

type Reply = { success: boolean; text?: string; error?: string };
const en = translations.en;
const noop = () => {};
const onSendMessage = vi.fn();
const enqueue = vi.fn();
/** Ends the reading of a document, by its name. */
const finish = new Map<string, (reply: Reply) => void>();

beforeEach(() => {
  installFakeDraggyApi();
  const readDocument = (name: string) => new Promise<Reply>((resolve) => finish.set(name, resolve));
  Object.assign(window.draggy as object, { readDocument });
});
afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
  for (const chat of ["c", "other"]) forgetDraft(chat);
  localStorage.clear();
  finish.clear();
  vi.clearAllMocks();
});

const screenOf = (chat: Partial<ChatSession> = {}) => (
  <ChatScreen
    model="m"
    chat={{ id: "c", title: "", messages: [{ id: "1", role: "user", content: "hi" }], updatedAt: 1, isGenerating: false, ...chat } as ChatSession}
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
const box = () => document.querySelector("form textarea") as HTMLTextAreaElement;
const pdf = (name: string) => new File(["%PDF"], name, { type: "application/pdf" });
const drop = (...files: File[]) =>
  act(async () => void fireEvent.drop(box(), { dataTransfer: { types: ["Files"], files, getData: () => "", dropEffect: "copy" } }));
const type = (value: string) => fireEvent.change(box(), { target: { value } });
const enter = () => act(async () => void fireEvent.keyDown(box(), { key: "Enter" }));
const read = (name: string, reply: Reply = { success: true, text: `text of ${name}` }) => act(async () => finish.get(name)!(reply));
const sentFiles = () => (onSendMessage.mock.calls[0][1] as { name: string }[]).map((file) => file.name);

describe("a file that is still being read", () => {
  it("shows from the drop on, and holds the message until it is read", async () => {
    render(screenOf());
    await drop(pdf("report.pdf"), pdf("notes.pdf"));
    expect(screen.getByText("report.pdf").closest("[aria-busy=true]")).toBeTruthy();
    expect(screen.getByText("notes.pdf")).toBeTruthy();

    type("summarise this");
    await enter();
    await read("report.pdf");
    expect(onSendMessage).not.toHaveBeenCalled();
    expect(box().value).toBe("summarise this");
    expect(screen.getByText(en.sendsOnceRead)).toBeTruthy();

    await read("notes.pdf");
    expect(onSendMessage).toHaveBeenCalledTimes(1);
    expect(onSendMessage.mock.calls[0][0]).toBe("summarise this");
    expect(sentFiles()).toEqual(["report.pdf", "notes.pdf"]);
    expect(box().value).toBe("");
    expect(screen.queryByText("report.pdf")).toBeNull();
  });

  it("leaves the keyboard in the message box after choosing files, so that Enter sends", () => {
    render(screenOf());
    fireEvent.click(screen.getByRole("button", { name: en.composerAdd }));
    fireEvent.click(screen.getByRole("menuitem", { name: en.addFiles }));
    expect(document.activeElement).toBe(box());
  });

  it("goes nowhere by itself when nobody pressed Send", async () => {
    render(screenOf());
    await drop(pdf("report.pdf"));
    type("summarise this");
    await read("report.pdf");
    expect(onSendMessage).not.toHaveBeenCalled();
    expect(screen.getByText("report.pdf").closest("[aria-busy=true]")).toBeNull();
  });

  it("keeps the message back when it cannot be read, and the next Enter sends it without the file", async () => {
    render(screenOf());
    await drop(pdf("broken.pdf"), pdf("notes.pdf"));
    type("summarise this");
    await enter();
    await read("broken.pdf", { success: false, error: "not a PDF" });
    await read("notes.pdf");
    expect(onSendMessage).not.toHaveBeenCalled();
    expect(screen.getByRole("alert").textContent).toContain("broken.pdf");

    await enter();
    expect(sentFiles()).toEqual(["notes.pdf"]);
  });

  it("can be taken out when it never ends, and the next Enter sends the message without it", async () => {
    render(screenOf());
    await drop(pdf("endless.pdf"), pdf("notes.pdf"));
    type("summarise this");
    await enter();
    await act(async () => void fireEvent.click(screen.getAllByRole("button", { name: "Remove" })[0]));
    expect(document.activeElement).toBe(box());
    await read("notes.pdf");
    expect(onSendMessage).not.toHaveBeenCalled();
    await enter();
    expect(sentFiles()).toEqual(["notes.pdf"]);

    await read("endless.pdf");
    expect(screen.queryByText("endless.pdf")).toBeNull();
  });

  it("does not send a text that was changed after Enter", async () => {
    render(screenOf());
    await drop(pdf("report.pdf"));
    type("summarise this");
    await enter();
    type("summarise this, and");
    await read("report.pdf");
    expect(onSendMessage).not.toHaveBeenCalled();
    expect(box().value).toBe("summarise this, and");
  });

  it("does not send when another file was added after Enter", async () => {
    render(screenOf());
    await drop(pdf("report.pdf"));
    type("summarise these");
    await enter();
    await drop(pdf("notes.pdf"));
    await read("report.pdf");
    await read("notes.pdf");
    expect(onSendMessage).not.toHaveBeenCalled();
    await enter();
    expect(sentFiles()).toEqual(["report.pdf", "notes.pdf"]);
  });

  it("does not send when a text was pasted as a card after Enter", async () => {
    const reading = [{ name: "report.pdf", isMedia: false, takenOut: new AbortController() }];
    const read = { name: "report.pdf", type: "application/pdf", content: "text" };
    const card = { name: "Pasted text", type: "text/plain", content: "long" };
    const ui = (files: (typeof read)[], left = reading) => <ComposerPreview attachedFiles={files} reading={left} onSendMessage={onSendMessage} />;
    const { rerender } = render(ui([]));
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "summarise this" } });
    fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
    rerender(ui([card]));
    await act(async () => rerender(ui([card, read], [])));
    expect(onSendMessage).not.toHaveBeenCalled();
  });

  it("is not dropped by a reload without a question", async () => {
    render(screenOf());
    await drop(pdf("report.pdf"));
    expect(await keepDraftFiles()).toBe(false);
  });

  it("stays with its chat, which sends nothing while another one is open", async () => {
    const { rerender } = render(screenOf());
    await drop(pdf("report.pdf"));
    type("summarise this");
    await enter();
    rerender(screenOf({ id: "other" }));
    expect(screen.queryByText("report.pdf")).toBeNull();
    await read("report.pdf");
    expect(onSendMessage).not.toHaveBeenCalled();

    rerender(screenOf());
    expect(screen.getByText("report.pdf")).toBeTruthy();
    expect(box().value).toBe("summarise this");
    expect(onSendMessage).not.toHaveBeenCalled();
  });

  it("is queued with its message during a reply", async () => {
    const queue = { chatId: "c", running: true, queue: [], enqueue } as unknown as ComposerQueue;
    render(<ComposerQueueContext.Provider value={queue}>{screenOf({ isGenerating: true })}</ComposerQueueContext.Provider>);
    await drop(pdf("report.pdf"));
    type("then this");
    await enter();
    expect(enqueue).not.toHaveBeenCalled();
    await read("report.pdf");
    expect(enqueue).toHaveBeenCalledTimes(1);
    expect(enqueue.mock.calls[0][0]).toBe("then this");
    expect(enqueue.mock.calls[0][1]).toHaveLength(1);
  });

  it("is queued by Send beside Stop too, which turns while it waits", async () => {
    const queue = { chatId: "c", running: true, queue: [], enqueue } as unknown as ComposerQueue;
    render(<ComposerQueueContext.Provider value={queue}>{screenOf({ isGenerating: true })}</ComposerQueueContext.Provider>);
    await drop(pdf("report.pdf"));
    type("then this");
    const send = () => screen.getByRole("button", { name: "Send" });
    expect(send().title).toContain(en.queueAdd);
    await act(async () => send().click());
    expect(send().title).toBe(en.sendsOnceRead);
    expect(enqueue).not.toHaveBeenCalled();
    await read("report.pdf");
    expect(enqueue).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("button", { name: "Send" })).toBeNull();
  });
});

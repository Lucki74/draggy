// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { forgetDraft, keepDraftFiles, readDraft, updateDraft, useDraft } from "../chat/composerDrafts";
import type { Attachment } from "../types";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

/** Files attached to a message that is not sent yet are still there after a restart. */

let fake: ReturnType<typeof installFakeDraggyApi>;
let nextId = 0;
const file = (name: string): Attachment => ({ name, type: "image/png", content: `data:${name}` });
const stored = (name: string) => ({ ...file(name), hash: `hash of data:${name}` });
const newChat = () => `chat-files-${++nextId}`;
const open = (chat: string, key = `draft_${chat}`) => renderHook(() => useDraft(chat, key));
const names = (files: Attachment[] = []) => files.map(({ name }) => name);
const chats = () => window.draggy!.chats;

beforeEach(() => void (fake = installFakeDraggyApi()));
afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
  vi.restoreAllMocks();
});

describe("the files of an unsent message", () => {
  it("are stored as they are attached, and come back in their order", async () => {
    const [one, other] = [newChat(), newChat()];
    const draft = open(one);
    act(() => draft.result.current.setFiles([file("a.png"), file("b.png")]));
    act(() => updateDraft(`draft_${other}`, () => ({ files: [file("c.png")] })));
    expect(await keepDraftFiles()).toBe(true);
    expect(names(fake.draftFiles.get(`draft_${one}`))).toEqual(["a.png", "b.png"]);
    expect(names(fake.draftFiles.get(`draft_${other}`))).toEqual(["c.png"]);

    const restarted = newChat();
    fake.draftFiles.set(`draft_${restarted}`, fake.draftFiles.get(`draft_${one}`)!);
    const again = open(restarted);
    await waitFor(() => expect(again.result.current.files).toEqual([file("a.png"), file("b.png")]));
  });

  it("are waited for while they are being written", async () => {
    const key = `draft_${newChat()}`;
    updateDraft(key, () => ({ files: [file("first.png")] }));
    await keepDraftFiles();
    const save = chats().saveDraftFiles;
    let written = () => {};
    const disk = new Promise<void>((resolve) => (written = resolve));
    vi.spyOn(chats(), "saveDraftFiles").mockImplementation(async (...args) => (await disk, save(...args)));
    updateDraft(key, () => ({ files: [file("big.png")] }));
    const kept = keepDraftFiles();
    setTimeout(written, 20);
    expect(await kept).toBe(true);
    expect(names(fake.draftFiles.get(key))).toEqual(["big.png"]);
  });

  it("do not replace the stored ones when one is attached before those are read", async () => {
    const chat = newChat();
    fake.draftFiles.set(`draft_${chat}`, [stored("before.png")]);
    const draft = open(chat);
    act(() => draft.result.current.setFiles([file("new.png")]));
    await act(async () => void (await keepDraftFiles()));
    expect(names(draft.result.current.files)).toEqual(["before.png", "new.png"]);
    expect(names(fake.draftFiles.get(`draft_${chat}`))).toEqual(["before.png", "new.png"]);
  });

  it("go once the message is sent or its chat is deleted", async () => {
    const [sent, deleted] = [newChat(), newChat()];
    for (const chat of [sent, deleted]) updateDraft(`draft_${chat}`, () => ({ files: [file("a.png")] }));
    updateDraft(`draft_${sent}`, () => ({ files: [] }));
    forgetDraft(deleted);
    await keepDraftFiles();
    expect(fake.draftFiles.get(`draft_${sent}`)).toEqual([]);
    expect(fake.draftFiles.get(`draft_${deleted}`)).toEqual([]);
    expect(readDraft(`draft_${deleted}`).files).toEqual([]);
  });

  it("of a temporary chat are never stored", async () => {
    const [load, save] = [vi.spyOn(chats(), "loadDraftFiles"), vi.spyOn(chats(), "saveDraftFiles")];
    const chat = newChat();
    const draft = open(chat, `draft_temporary_${chat}`);
    act(() => draft.result.current.setFiles([file("secret.png")]));
    expect(await keepDraftFiles()).toBe(true);
    expect(load).not.toHaveBeenCalled();
    expect(save).not.toHaveBeenCalled();
  });

  it("are named when their content is gone", async () => {
    vi.spyOn(chats(), "loadDraftFiles").mockResolvedValue({ success: true, files: [stored("here.png")], gone: ["clip.mp4"] });
    const chat = newChat();
    const draft = open(chat);
    await waitFor(() => expect(draft.result.current.refused).toEqual(["clip.mp4 is no longer stored. Attach it again to send it."]));
    expect(names(draft.result.current.files)).toEqual(["here.png"]);
    await waitFor(() => expect(names(fake.draftFiles.get(`draft_${chat}`))).toEqual(["here.png"]));
  });

  it("cross to the store once, and again only when it has lost them", async () => {
    const save = vi.spyOn(chats(), "saveDraftFiles");
    const key = `draft_${newChat()}`;
    const big = file("big.png");
    updateDraft(key, () => ({ files: [big] }));
    await keepDraftFiles();
    updateDraft(key, () => ({ files: [big, file("b.png")] }));
    await keepDraftFiles();
    expect(save.mock.lastCall![1].map(({ content }) => content)).toEqual([undefined, "data:b.png"]);

    fake.draftFiles.clear();
    updateDraft(key, () => ({ files: [big] }));
    await keepDraftFiles();
    expect(fake.draftFiles.get(key)).toMatchObject([big]);
  });

  it("are asked about before a reload when they could not be stored, and stored once that works again", async () => {
    const save = vi.spyOn(chats(), "saveDraftFiles").mockResolvedValue({ success: false, error: "disk full" });
    const key = `draft_${newChat()}`;
    updateDraft(key, () => ({ files: [file("a.png")] }));
    expect(await keepDraftFiles()).toBe(false);
    save.mockRestore();
    expect(await keepDraftFiles()).toBe(true);
    expect(names(fake.draftFiles.get(key))).toEqual(["a.png"]);
  });
});

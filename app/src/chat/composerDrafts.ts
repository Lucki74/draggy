import { useCallback, useEffect, useSyncExternalStore, type SetStateAction } from "react";
import type { Attachment, ChatSession } from "../types";
import { logRendererEvent, logSwallow } from "../logger";
import { writeLocalStorage } from "../utils";

/** What the user has typed and attached but not sent. It belongs to a chat, not to the composer on screen,
 * so it stays put when another chat opens. The text survives a restart, the attachments only a reload. */

export interface Draft {
  text: string;
  files: Attachment[];
}

const SAVE_DELAY_MS = 300;

const drafts = new Map<string, Draft>();
const pendingSaves = new Map<string, ReturnType<typeof setTimeout>>();
const listeners = new Set<() => void>();
/** The draft key each opened chat last had: a new chat gets its own once a message is sent. */
const keyOfChat = new Map<string, string>();
const deletedChats = new Set<string>();

/** Where a chat's unsent text is kept. A chat with nothing sent yet shares one key per mode, so a
 * draft typed on the new chat screen is still there the next time it opens. */
export function draftKeyFor(chat: Pick<ChatSession, "id" | "messages" | "unloaded">, surface: "chat" | "code"): string {
  return chat.messages.length === 0 && !chat.unloaded ? `draft_new_${surface}` : `draft_${chat.id}`;
}

function storedText(key: string): string {
  try {
    return localStorage.getItem(key) ?? "";
  } catch (error) {
    logSwallow("chat", error, "without storage a draft starts empty");
    return "";
  }
}

export function readDraft(key: string): Draft {
  let draft = drafts.get(key);
  if (!draft) {
    draft = { text: storedText(key), files: [] };
    drafts.set(key, draft);
  }
  return draft;
}

function saveText(key: string): boolean {
  clearTimeout(pendingSaves.get(key));
  pendingSaves.delete(key);
  const text = drafts.get(key)?.text;
  if (text === undefined) return true;
  if (text) return writeLocalStorage(key, text);
  try {
    localStorage.removeItem(key);
  } catch (error) {
    logSwallow("chat", error, "without storage no draft was saved either");
  }
  return true;
}

export function updateDraft(key: string, change: (draft: Draft) => Partial<Draft>): void {
  const before = readDraft(key);
  const after = { ...before, ...change(before) };
  drafts.set(key, after);
  if (after.text !== before.text) {
    clearTimeout(pendingSaves.get(key));
    // An emptied draft was sent or cleared, so it may not come back after a restart.
    if (after.text) pendingSaves.set(key, setTimeout(() => saveText(key), SAVE_DELAY_MS));
    else saveText(key);
  }
  for (const listener of [...listeners]) listener();
}

/** The draft of a chat that may have been left, or sent its first message, since the key was last looked up. */
export const draftKeyOfChat = (chatId: string): string => keyOfChat.get(chatId) ?? `draft_${chatId}`;

/** A deleted chat's draft goes with it. A file or dictation still on its way finds no chat to go to. */
export function forgetDraft(chatId: string): void {
  const key = `draft_${chatId}`;
  updateDraft(key, () => ({ text: "", files: [] }));
  drafts.delete(key);
  keyOfChat.delete(chatId);
  deletedChats.add(chatId);
}

export const draftForgotten = (chatId: string): boolean => deletedChats.has(chatId);

/** Text that is safely stored need not stay in memory. Attachments have no other place. */
function releaseDraft(key: string): void {
  if (saveText(key) && drafts.get(key)?.files.length === 0) drafts.delete(key);
}

/** Writes text typed in the last moment, which the pause in typing had not saved yet. */
export function saveDraftTexts(): void {
  for (const key of [...pendingSaves.keys()]) saveText(key);
}

/** Holds the attachments of every draft while the window reloads. Local storage is too small for pictures. */
const FILES_KEY = "draggy_reload_draft_files";

/** Puts attachments where the reloaded page finds them. False when they could not be kept. */
export async function keepDraftFiles(): Promise<boolean> {
  const files = Object.fromEntries([...drafts].filter(([, draft]) => draft.files.length > 0).map(([key, draft]) => [key, draft.files]));
  if (Object.keys(files).length === 0) return true;
  try {
    const answer = await window.draggy?.db?.set(FILES_KEY, JSON.stringify(files));
    if (!answer?.success) {
      logRendererEvent("chat", "WARN", "attachments not kept for the reload", { reason: answer?.error ?? "" });
      return false;
    }
    sessionStorage.setItem(FILES_KEY, "kept");
    return true;
  } catch (error) {
    logSwallow("chat", error, "the user is asked before the attachments are lost");
    return false;
  }
}

/** Gives the drafts back the attachments they had before the reload, then drops the copy. */
export async function restoreDraftFiles(): Promise<void> {
  try {
    if (sessionStorage.getItem(FILES_KEY) === null) return;
    sessionStorage.removeItem(FILES_KEY);
    const saved = await window.draggy?.db?.get(FILES_KEY);
    const files = JSON.parse(saved?.value || "{}") as Record<string, Attachment[]>;
    for (const [key, kept] of Object.entries(files)) updateDraft(key, (draft) => ({ files: [...kept, ...draft.files] }));
    await window.draggy?.db?.set(FILES_KEY, "");
  } catch (error) {
    logSwallow("chat", error, "the draft comes back without its attachments");
  }
}

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

const next = <T,>(action: SetStateAction<T>, current: T): T =>
  typeof action === "function" ? (action as (current: T) => T)(current) : action;

export function useDraft(chatId: string, key: string) {
  const { text, files } = useSyncExternalStore(subscribe, () => readDraft(key));

  useEffect(() => {
    keyOfChat.set(chatId, key);
    deletedChats.delete(chatId);
    return () => releaseDraft(key);
  }, [chatId, key]);

  const setText = useCallback(
    (action: SetStateAction<string>) => updateDraft(key, (draft) => ({ text: next(action, draft.text) })),
    [key],
  );
  const setFiles = useCallback(
    (action: SetStateAction<Attachment[]>) => updateDraft(key, (draft) => ({ files: next(action, draft.files) })),
    [key],
  );
  return { text, files, setText, setFiles };
}

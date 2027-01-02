import { useCallback, useEffect, useLayoutEffect, useRef, useSyncExternalStore, type SetStateAction } from "react";
import type { Attachment, ChatSession } from "../types";
import { logRendererEvent, logSwallow } from "../logger";
import { writeLocalStorage } from "../utils";
import { isPasted } from "./pastedText";

/** What the user has typed and attached but not sent. It belongs to a chat, not to the composer on screen,
 * so it stays put when another chat opens. Typed and pasted text survives a restart, other attachments only a reload. */

export interface Draft {
  text: string;
  files: Attachment[];
  reading: FileBeingRead[];
  /** Counts the files that brought up a line for the user, such as why one was refused. */
  remarks: number;
  /** Why files were not taken, one line each. They stay until the message goes, so nobody sends it believing the file is in. */
  refused: string[];
}

/** A file on its way into the draft. Its signal ends when the user takes it out. */
export interface FileBeingRead {
  name: string;
  /** Becomes a tile, as pictures, videos and sounds do. Any other file becomes a chip. */
  isMedia: boolean;
  takenOut: AbortController;
}

const SAVE_DELAY_MS = 300;

const drafts = new Map<string, Draft>();
const pendingSaves = new Map<string, ReturnType<typeof setTimeout>>();
const listeners = new Set<() => void>();
/** The draft key each opened chat last had: a new chat gets its own once a message is sent. */
const keyOfChat = new Map<string, string>();
const deletedChats = new Set<string>();

/** A temporary chat's draft has a key of its own, which is never written to storage. */
const TEMPORARY_PREFIX = "draft_temporary_";
const memoryOnly = (key: string) => key.startsWith(TEMPORARY_PREFIX);

/** Where a chat's unsent text is kept. A chat with nothing sent yet shares one key per mode, so a
 * draft typed on the new chat screen is still there the next time it opens. */
export function draftKeyFor(chat: Pick<ChatSession, "id" | "messages" | "unloaded" | "temporary">, surface: "chat" | "code"): string {
  if (chat.temporary) return `${TEMPORARY_PREFIX}${chat.id}`;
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

const PASTED_SUFFIX = "_pasted";
const pastedKey = (key: string) => `${key}${PASTED_SUFFIX}`;

/** What the pasted text of all drafts together may take. The app's settings and typed drafts share the same few megabytes. */
export const MOST_SAVED_PASTE_CHARS = 1_000_000;

function storedPastes(key: string): Attachment[] {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(pastedKey(key)) ?? "[]");
    return Array.isArray(saved) ? saved.filter((file): file is Attachment => typeof file?.content === "string" && isPasted(file)) : [];
  } catch (error) {
    logSwallow("chat", error, "a pasted text that cannot be read is left out of the draft");
    return [];
  }
}

/** The characters that the pasted text of the other drafts takes. */
function savedElsewhere(key: string): number {
  let total = 0;
  for (let index = 0; index < localStorage.length; index++) {
    const other = localStorage.key(index)!;
    if (other.endsWith(PASTED_SUFFIX) && other !== pastedKey(key)) total += localStorage.getItem(other)!.length;
  }
  return total;
}

function savePastes(key: string, files: Attachment[]): void {
  if (memoryOnly(key)) return;
  const pasted = files.filter(isPasted);
  const saved = JSON.stringify(pasted);
  try {
    if (pasted.length > 0 && savedElsewhere(key) + saved.length <= MOST_SAVED_PASTE_CHARS && writeLocalStorage(pastedKey(key), saved)) return;
    // Also when there was no room: the entry from before would bring back a card that is outdated.
    localStorage.removeItem(pastedKey(key));
  } catch (error) {
    logSwallow("chat", error, "without storage no pasted text was saved either");
  }
}

/** The files attached to all drafts together. */
export const draftFiles = (): Attachment[] => [...drafts.values()].flatMap((draft) => draft.files);

export function readDraft(key: string): Draft {
  let draft = drafts.get(key);
  if (!draft) {
    draft = { text: storedText(key), files: storedPastes(key), reading: [], remarks: 0, refused: [] };
    drafts.set(key, draft);
  }
  return draft;
}

function saveText(key: string): boolean {
  clearTimeout(pendingSaves.get(key));
  pendingSaves.delete(key);
  // False keeps it in memory when the composer goes away.
  if (memoryOnly(key)) return false;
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
  if (after.files !== before.files) savePastes(key, after.files);
  for (const listener of [...listeners]) listener();
}

/** The draft of a chat that may have been left, or sent its first message, since the key was last looked up. */
export const draftKeyOfChat = (chatId: string): string => keyOfChat.get(chatId) ?? `draft_${chatId}`;

/** A deleted chat's draft goes with it. A file or dictation still on its way finds no chat to go to. */
export function forgetDraft(chatId: string): void {
  for (const key of [`draft_${chatId}`, `${TEMPORARY_PREFIX}${chatId}`]) {
    for (const file of readDraft(key).reading) file.takenOut.abort();
    updateDraft(key, () => ({ text: "", files: [], reading: [], refused: [] }));
    drafts.delete(key);
  }
  keyOfChat.delete(chatId);
  deletedChats.add(chatId);
}

export const draftForgotten = (chatId: string): boolean => deletedChats.has(chatId);

/** Puts a message that could not be sent back into its chat's draft, ahead of what was typed since. */
export function returnToDraft(chatId: string, text: string, files: Attachment[] = []): void {
  if (draftForgotten(chatId)) return;
  updateDraft(draftKeyOfChat(chatId), (draft) => ({
    text: draft.text.trim() ? `${text}\n${draft.text}` : text,
    files: [...files, ...draft.files],
  }));
}

/** Text that is safely stored need not stay in memory. Attachments and refusals have no other place. */
function releaseDraft(key: string): void {
  const draft = drafts.get(key);
  if (saveText(key) && draft?.files.length === 0 && draft.reading.length === 0 && draft.refused.length === 0) drafts.delete(key);
}

/** Writes text typed in the last moment, which the pause in typing had not saved yet. */
export function saveDraftTexts(): void {
  for (const key of [...pendingSaves.keys()]) saveText(key);
}

/** Holds the attachments of every draft while the window reloads. Local storage is too small for pictures. */
const FILES_KEY = "draggy_reload_draft_files";

/** Puts attachments where the reloaded page finds them. False when one could not be kept, as one that is still being read. */
export async function keepDraftFiles(): Promise<boolean> {
  const files = Object.fromEntries([...drafts].filter(([key, draft]) => draft.files.length > 0 && !memoryOnly(key)).map(([key, draft]) => [key, draft.files]));
  const allRead = [...drafts.values()].every((draft) => draft.reading.length === 0);
  if (Object.keys(files).length === 0) return allRead;
  try {
    const answer = await window.draggy?.db?.set(FILES_KEY, JSON.stringify(files));
    if (!answer?.success) {
      logRendererEvent("chat", "WARN", "attachments not kept for the reload", { reason: answer?.error ?? "" });
      return false;
    }
    sessionStorage.setItem(FILES_KEY, "kept");
    return allRead;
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
    if (!saved?.success) {
      // Unread is not "none": the copy stays, for the next reload to give back.
      sessionStorage.setItem(FILES_KEY, "kept");
      throw new Error(saved?.error);
    }
    const files = JSON.parse(saved.value || "{}") as Record<string, Attachment[]>;
    // Pasted text also survives by itself, so its card may be back already.
    const same = (one: Attachment) => (other: Attachment) => one.type === other.type && one.name === other.name && one.content === other.content;
    for (const [key, kept] of Object.entries(files)) {
      updateDraft(key, (draft) => ({ files: [...kept, ...draft.files.filter((file) => !kept.some(same(file)))] }));
    }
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
  const { text, files, reading, remarks, refused } = useSyncExternalStore(subscribe, () => readDraft(key));

  // A new chat gets its own key once its first message is in. What was typed since the send moves along.
  const shown = useRef({ chatId, key });
  useLayoutEffect(() => {
    const before = shown.current;
    shown.current = { chatId, key };
    if (before.chatId !== chatId || before.key === key || key !== `draft_${chatId}`) return;
    const typed = readDraft(before.key);
    if (!typed.text && typed.files.length === 0 && typed.reading.length === 0 && typed.refused.length === 0) return;
    updateDraft(key, () => typed);
    updateDraft(before.key, () => ({ text: "", files: [], reading: [], refused: [] }));
  }, [chatId, key]);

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
  const setRefused = useCallback(
    (action: SetStateAction<string[]>) => updateDraft(key, (draft) => ({ refused: next(action, draft.refused) })),
    [key],
  );
  return { text, files, reading, remarks, refused, setText, setFiles, setRefused };
}

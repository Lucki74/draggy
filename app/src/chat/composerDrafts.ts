import { useCallback, useEffect, useLayoutEffect, useRef, useSyncExternalStore, type SetStateAction } from "react";
import type { Attachment, ChatSession } from "../types";
import { uiFill } from "../i18n";
import { logSwallow } from "../logger";
import { writeLocalStorage } from "../utils";
import { loadDraftFiles, saveDraftFiles } from "./draftFileStore";
import { isPasted } from "./pastedText";

/** What the user has typed and attached but not sent. It belongs to a chat, not to the composer on screen,
 * so it stays put when another chat opens, and is there again after a restart. */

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

/** Where earlier versions kept the pasted text of a draft. */
const pastedKey = (key: string) => `${key}_pasted`;

function storedPastes(key: string): Attachment[] {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(pastedKey(key)) ?? "[]");
    return Array.isArray(saved) ? saved.filter((file): file is Attachment => typeof file?.content === "string" && isPasted(file)) : [];
  } catch (error) {
    logSwallow("chat", error, "a pasted text that cannot be read is left out of the draft");
    return [];
  }
}

/** The files attached to all drafts that were open since the start. */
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
  if (after.files !== before.files && after.files.length + before.files.length > 0 && !memoryOnly(key)) {
    unsaved.add(key);
    void syncFiles(key);
  }
  tell();
}

function tell(): void {
  for (const listener of [...listeners]) listener();
}

/** Drafts whose files changed since they were last stored. */
const unsaved = new Set<string>();
/** Drafts whose stored files were read. Before that a save would overwrite files nobody has seen. */
const fetched = new Set<string>();
const syncing = new Map<string, Promise<void>>();

/** Brings back the files a draft had before a restart, then stores the ones it has now. */
function syncFiles(key: string): Promise<void> {
  let work = syncing.get(key);
  if (!work) {
    if (memoryOnly(key) || !window.draggy?.chats || (fetched.has(key) && !unsaved.has(key))) return Promise.resolve();
    work = (async () => {
      try {
        if (!fetched.has(key)) await fetchFiles(key);
        while (unsaved.has(key)) {
          unsaved.delete(key);
          try {
            await saveDraftFiles(key, drafts.get(key)?.files ?? []);
          } catch (error) {
            unsaved.add(key);
            throw error;
          }
        }
        localStorage.removeItem(pastedKey(key));
      } catch (error) {
        logSwallow("chat", error, "the files stay in memory, and the next change stores them again");
      } finally {
        syncing.delete(key);
      }
    })();
    syncing.set(key, work);
  }
  return work;
}

async function fetchFiles(key: string): Promise<void> {
  const { files, gone } = await loadDraftFiles(key);
  fetched.add(key);
  const draft = drafts.get(key);
  if (!draft) return;
  if (draft.files.length > 0 || gone.length > 0) unsaved.add(key);
  if (files.length === 0 && gone.length === 0) return;
  const refused = [...gone.map((name) => uiFill("draftFileGone", { name })), ...draft.refused];
  drafts.set(key, { ...draft, files: [...files, ...draft.files], refused });
  tell();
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

/** Text that is safely stored need not stay in memory. Attachments are big to fetch again, and refusals have no other place. */
function releaseDraft(key: string): void {
  const draft = drafts.get(key);
  if (!saveText(key) || unsaved.has(key) || syncing.has(key)) return;
  if (draft?.files.length === 0 && draft.reading.length === 0 && draft.refused.length === 0) {
    drafts.delete(key);
    fetched.delete(key);
  }
}

/** Writes text typed in the last moment, which the pause in typing had not saved yet. */
export function saveDraftTexts(): void {
  for (const key of [...pendingSaves.keys()]) saveText(key);
}

/** Stores the attachments of every draft before the page goes. False when one could not be, as one that is still being read. */
export async function keepDraftFiles(): Promise<boolean> {
  await Promise.all([...unsaved, ...syncing.keys()].map(syncFiles));
  return unsaved.size === 0 && [...drafts.values()].every((draft) => draft.reading.length === 0);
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
    void syncFiles(key);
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

import { createContext, useCallback, useContext, useSyncExternalStore } from "react";
import type { SkillDraft } from "../agent/skillDraft";
import { holdReload } from "../reload/unfinished";
import type { ResearchPlan } from "../research/run";

/** What was changed in a row of a chat and not sent yet. A row goes when another chat opens or when it is scrolled far
 * away, so this stands outside it until it is sent, cancelled or deleted with its chat. */

/** The chat whose rows are drawn. */
export const ChatIdContext = createContext("");

/** One kind of open edits, by chat and by the id of what is edited, so an edit never shows in another place. */
export interface OpenEdits<T> {
  read: (chatId: string, id: string) => T | undefined;
  /** Without an edit, the one that is there goes. */
  write: (chatId: string, id: string, edit?: T) => void;
}

const listeners = new Set<() => void>();
const forgetters: ((chatId: string) => void)[] = [];

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

function tell(): void {
  for (const listener of [...listeners]) listener();
}

/** `isUnsaved` tells by an edit and by how it began whether a reload would lose something typed. */
function openEdits<T>(isUnsaved: (edit: T, first: T) => boolean): OpenEdits<T> {
  const chats = new Map<string, Map<string, { edit: T; first: T }>>();
  forgetters.push((chatId) => chats.delete(chatId));
  // Held here and not by the row, since a row that is not drawn can have an edit too.
  holdReload({
    list: () =>
      [...chats.values()].flatMap((edits) =>
        [...edits.values()].filter(({ edit, first }) => isUnsaved(edit, first)).map(() => "text" as const),
      ),
  });
  return {
    read: (chatId, id) => chats.get(chatId)?.get(id)?.edit,
    write(chatId, id, edit) {
      const edits = chats.get(chatId) ?? new Map<string, { edit: T; first: T }>();
      if (edit === undefined) edits.delete(id);
      else edits.set(id, { edit, first: edits.get(id)?.first ?? edit });
      if (edits.size > 0) chats.set(chatId, edits);
      else chats.delete(chatId);
      tell();
    },
  };
}

export interface MessageEdit {
  text: string;
  /** How wide the message was, for the box that takes its place. */
  width: number;
  /** How many versions the message had when this was sent. Not set while the text changes. */
  sentAt?: number;
}

export interface SkillEdit {
  draft: SkillDraft;
  /** Set once the skill is saved, to the name it was saved under. */
  savedId?: string;
}

export const messageEdits = openEdits<MessageEdit>((edit, first) => edit.text !== first.text);
export const planEdits = openEdits<Pick<ResearchPlan, "subQuestions" | "depth" | "sources">>(() => true);
export const skillEdits = openEdits<SkillEdit>(
  ({ draft, savedId }, { draft: written }) =>
    savedId === undefined && (draft.name !== written.name || draft.description !== written.description || draft.body !== written.body),
);

/** The open edit of `id` in the chat on screen, and the call that changes it, or ends it when given none. */
export function useOpenEdit<T>(edits: OpenEdits<T>, id: string): [T | undefined, (edit?: T) => void] {
  const chatId = useContext(ChatIdContext);
  const edit = useSyncExternalStore(subscribe, () => edits.read(chatId, id));
  const change = useCallback((next?: T) => edits.write(chatId, id, next), [edits, chatId, id]);
  return [edit, change];
}

/** A deleted chat's open edits go with it. */
export function forgetOpenEdits(chatId: string): void {
  for (const forget of forgetters) forget(chatId);
  tell();
}

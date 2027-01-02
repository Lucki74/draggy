import { createContext } from "react";
import type { Attachment, QueuedMessage } from "../types";

/** Queue of the chat on screen, bound to its id by the app so the composer never acts on another chat. */
export interface ComposerQueue {
  chatId: string;
  /** A turn runs in this chat. False while its message only waits behind another chat's turn. */
  running: boolean;
  queue: QueuedMessage[];
  /** Notes the running turn has not read yet; the composer lists them above the queue. */
  pendingSteers?: string[];
  /** `typedText` is the line as typed when `content` is a command's prompt, here and in the calls below. */
  enqueue: (content: string, attachments?: Attachment[], typedText?: string) => void;
  steer: (content: string) => void;
  /** Takes back an unread note; false once the turn has read it. */
  unsteer?: (index: number) => boolean;
  sendNow: (content: string, attachments?: Attachment[], typedText?: string) => void;
  /** This and the two below are missing on a paired device, whose page can only add and remove. */
  editQueued?: (id: string, content: string, typedText?: string) => void;
  removeQueued: (id: string) => void;
  /** Offers to put back what Clear just removed: the queue and the notes for the running turn. */
  onCleared?: (items: QueuedMessage[], notes: string[]) => void;
  moveQueued?: (id: string, offset: number) => void;
  sendQueuedNow?: (id: string) => void;
}

/** What the user typed for a queued message; its content may be the prompt a command stands for. */
export const typedLine = (item: QueuedMessage) => item.typedText ?? item.content;

// MainColumn supplies the queue here instead of threading props through ChatScreen.
export const ComposerQueueContext = createContext<ComposerQueue | null>(null);

import { createContext } from "react";
import type { Attachment, QueuedMessage } from "../types";

/** Queue of the chat on screen, bound to its id by the app so the composer never acts on another chat. */
export interface ComposerQueue {
  chatId: string;
  queue: QueuedMessage[];
  /** Notes the running turn has not read yet; the transcript shows them as sent. */
  pendingSteers?: string[];
  enqueue: (content: string, attachments?: Attachment[]) => void;
  steer: (content: string) => void;
  /** Takes back an unread note; false once the turn has read it. */
  unsteer?: (index: number) => boolean;
  sendNow: (content: string, attachments?: Attachment[]) => void;
  editQueued: (id: string, content: string) => void;
  removeQueued: (id: string) => void;
  moveQueued: (id: string, offset: number) => void;
  sendQueuedNow: (id: string) => void;
}

// MainColumn supplies the queue here instead of threading props through ChatScreen.
export const ComposerQueueContext = createContext<ComposerQueue | null>(null);

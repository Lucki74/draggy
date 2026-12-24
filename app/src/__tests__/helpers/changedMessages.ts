import type { ChangedMessagesSave, ChatSession } from "../../types";

/** The stored chat after a save of its changed messages. Null when the stored messages are not the ones they changed. */
export function withChanges(stored: ChatSession | undefined, save: ChangedMessagesSave): ChatSession | null {
  if (!stored) return null;
  const messages = stored.messages.slice();
  for (const { position, message } of save.changed) {
    const held = messages[position];
    if (held ? held.id !== message.id : position !== messages.length) return null;
    messages[position] = message;
  }
  return messages.length === save.count ? { ...stored, ...save.chat, messages } : null;
}

import { useEffect, useState } from "react";
import { swallowed } from "../logger";
import { loadStoredPreview } from "../storage";
import type { ChatSession } from "../types";

/** The chats that are still only on disk, read one after the other to be looked at. They are never handed to the
 * store, so never saved, and they are let go once none is asked for. */
export function useReadChats(chats: ChatSession[]): ChatSession[] {
  // What was found for the version of a chat that was asked for; null when it could not be read.
  const [read, setRead] = useState<ReadonlyMap<string, { at: number; chat: ChatSession | null }>>(new Map());
  if (!chats.length && read.size) setRead(new Map());

  const foundFor = (chat: ChatSession) => {
    const found = read.get(chat.id);
    return found?.at === chat.updatedAt ? found : undefined;
  };
  const next = chats.find((chat) => chat.unloaded && !foundFor(chat));
  const id = next?.id;
  const at = next?.updatedAt;

  useEffect(() => {
    if (id === undefined || at === undefined) return;
    let live = true;
    void loadStoredPreview(id)
      .catch(swallowed("app", "a chat shows without what is in it", null))
      .then((found) => {
        if (live) setRead((now) => new Map(now).set(id, { at, chat: found?.session ?? null }));
      });
    return () => {
      live = false;
    };
  }, [id, at]);

  return chats.map((chat) => (chat.unloaded && foundFor(chat)?.chat) || chat);
}

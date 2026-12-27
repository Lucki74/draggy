import type { Attachment, QueuedMessage } from "../types";
import { swallowed } from "../logger";

/** The files of queued messages, by the message's id. They get a database of their own, as one photo can be larger
 * than everything the window's plain storage holds. */

const DATABASE = "draggy-queue";
const STORE = "files";

let opening: Promise<IDBDatabase> | null = null;

const settled = <T>(request: IDBRequest<T>) =>
  new Promise<T>((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });

async function inStore<T>(work: (store: IDBObjectStore) => Promise<T>): Promise<T> {
  opening ??= (async () => {
    const request = indexedDB.open(DATABASE, 1);
    request.onupgradeneeded = () => request.result.createObjectStore(STORE);
    return settled(request);
  })();
  const database = await opening.catch((error: unknown) => {
    opening = null;
    throw error;
  });
  return work(database.transaction(STORE, "readwrite").objectStore(STORE));
}

export function keepFiles(id: string, files: Attachment[]): void {
  void inStore((store) => settled(store.put(files, id))).catch(swallowed("chat", "the files are queued for this run only"));
}

export function dropFiles(id: string): void {
  void inStore((store) => settled(store.delete(id))).catch(swallowed("chat", "a later start drops the files"));
}

/** The files of the messages that have some, and forgets the files of messages that no queue holds any more. */
export async function readFiles(queues: Record<string, QueuedMessage[]>): Promise<Map<string, Attachment[]>> {
  const wanted = new Set(Object.values(queues).flatMap((queue) => queue.filter((item) => item.filesUnread).map((item) => item.id)));
  const found = new Map<string, Attachment[]>();
  if (wanted.size === 0) return found;
  try {
    // Read in one go, so a message cleared meanwhile can still be put back with its files.
    const [keys, files] = await inStore((store) => Promise.all([settled(store.getAllKeys()), settled(store.getAll())]));
    keys.forEach((key, at) => {
      const id = String(key);
      if (wanted.has(id)) found.set(id, files[at] as Attachment[]);
      else dropFiles(id);
    });
  } catch (error) {
    swallowed("chat", "the queued messages are there without their files")(error);
  }
  return found;
}

/** A queue with its files in place, once they are read. */
export const withFiles = (queue: QueuedMessage[], files: Map<string, Attachment[]>): QueuedMessage[] =>
  queue.map(({ filesUnread, ...item }) => (filesUnread && files.has(item.id) ? { ...item, attachments: files.get(item.id) } : item));

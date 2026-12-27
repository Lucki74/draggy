import type { QueuedMessage } from "../types";
import { logSwallow } from "../logger";
import type { AgentTurn } from "../chat/agentPolicy";
import { dropFiles, keepFiles } from "./queuedFiles";

/** Queued messages survive a restart the way drafts do, in this window's storage. Attachments are
 * kept apart: a picture or two would fill the space drafts also need. */

type SavedMessage = Omit<QueuedMessage, "attachments" | "filesUnread"> & { files?: true };

const PREFIX = "queue_";
const keyFor = (chatId: string) => `${PREFIX}${chatId}`;

function savedAgent(value: unknown): AgentTurn | undefined {
  const agent = value as Partial<AgentTurn> | null;
  return agent && typeof agent.id === "string" && typeof agent.permissions === "string" ? (agent as AgentTurn) : undefined;
}

function parse(raw: string | null): SavedMessage[] {
  const saved = JSON.parse(raw || "[]") as unknown;
  if (!Array.isArray(saved)) return [];
  return saved
    .filter(
      (item): item is SavedMessage =>
        Boolean(item) && typeof item.id === "string" && typeof item.content === "string",
    )
    .map((item) => ({ ...item, agent: savedAgent(item.agent) }));
}

/** Every conversation's saved queue, read once when the app starts. The files are read after it, by `readFiles`. */
export function loadQueues(): Record<string, QueuedMessage[]> {
  const queues: Record<string, QueuedMessage[]> = {};
  try {
    for (let index = 0; index < localStorage.length; index++) {
      const key = localStorage.key(index);
      if (!key?.startsWith(PREFIX)) continue;
      try {
        const queue = parse(localStorage.getItem(key)).map(({ files, ...item }) => (files ? { ...item, filesUnread: true as const } : item));
        if (queue.length > 0) queues[key.slice(PREFIX.length)] = queue;
      } catch (error) {
        logSwallow("chat", error, "a queue that cannot be read starts empty");
      }
    }
  } catch (error) {
    logSwallow("chat", error, "without storage the queues start empty");
  }
  return queues;
}

/** The messages whose files were kept when the queue was last saved. */
function savedWithFiles(chatId: string): Set<string> {
  try {
    return new Set(parse(localStorage.getItem(keyFor(chatId))).flatMap((item) => (item.files ? [item.id] : [])));
  } catch (error) {
    logSwallow("chat", error, "a queue that cannot be read is written over");
    return new Set();
  }
}

export function saveQueue(chatId: string, queue: QueuedMessage[]): void {
  try {
    const before = savedWithFiles(chatId);
    const stored = queue.map(({ attachments, filesUnread, ...item }): SavedMessage => {
      const files = Boolean(filesUnread || attachments?.length);
      if (files && !before.delete(item.id)) keepFiles(item.id, attachments!);
      return files ? { ...item, files: true } : item;
    });
    before.forEach(dropFiles);
    if (stored.length === 0) localStorage.removeItem(keyFor(chatId));
    else localStorage.setItem(keyFor(chatId), JSON.stringify(stored));
  } catch (error) {
    logSwallow("chat", error, "the queue still works for this run");
  }
}

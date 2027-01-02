import type { AppSettings, ChangedMessagesSave, ChatSession, ListedChat, Message, SearchStep } from "./types";
import { safeJsonParse, writeLocalStorage } from "./utils";
import { logRendererEvent } from "./logger";
import { uiText } from "./i18n";

export const SETTINGS_KEY = "draggy_settings";
export const CHATS_KEY = "draggy_chats";

const MIGRATION_FLAG = "migrated_from_localstorage";

export interface ChatSearchHit {
  chatId: string;
  messageId: string;
  title: string;
  excerpt: string;
}

export interface SaveOutcome {
  ok: boolean;
  reason: string;
}

export interface StorageBackend {
  readonly kind: "sqlite" | "localStorage";
  /** Every chat, with its messages left on disk where the backend can do that. */
  loadSessions(): Promise<ChatSession[]>;
  /** One chat with its messages. Null when it is not stored. */
  loadSession(id: string): Promise<ChatSession | null>;
  previewSession(id: string): Promise<ChatPreview | null>;
  /** `previous` is the version on disk, which lets a backend write only what changed since. */
  saveSession(session: ChatSession, previous?: ChatSession): Promise<SaveOutcome>;
  deleteSession(id: string): Promise<void>;
  /** Deletes all of them, or none when it fails. */
  deleteSessions(ids: string[]): Promise<void>;
  clearSessions(): Promise<void>;
  searchSessions(query: string): Promise<ChatSearchHit[]>;
  loadSettings(): Promise<Partial<AppSettings> | null>;
  saveSettings(settings: AppSettings): Promise<void>;
}

/** A chat read to be shown. Unless it is `whole`, large attachments are empty and it must never be saved. */
export interface ChatPreview {
  session: ChatSession;
  whole: boolean;
}

const isOpenPrompt = (step: SearchStep) => Boolean((step.approval && !step.answer) || (step.question && !step.reply));

/** The run a prompt waited on ended with the app, so it is closed the way Stop closes it: the call refused, the question skipped. */
const closePrompt = (step: SearchStep): SearchStep => ({ ...step, isComplete: true, ...(step.approval ? { answer: "no" as const } : { reply: "cancelled" as const }) });

const UNFINISHED_IMAGE = new Set(["loading-model", "queued", "generating"]);

/** A picture whose job died with the app reads as stopped, not drawing forever with a Stop that reaches nothing. */
/** A child counts as unfinished when it is running, queued, or still holds an open step such as a pending approval. */
const isUnfinishedSubagent = (step: SearchStep) =>
  step.type === "subagent" &&
  Boolean(step.subagent) &&
  (step.subagent?.status === "running" || step.subagent?.status === "queued" || !step.isComplete || step.subagent?.steps.some((child) => !child.isComplete || isOpenPrompt(child)));

/** A child run still going at quit reads as stopped, and its own unfinished steps are closed with it. */
function settleSubagent(step: SearchStep): SearchStep {
  if (!step.subagent) return step;
  const nested = step.subagent.steps.map((child) => (isOpenPrompt(child) ? closePrompt(child) : child.isComplete ? child : { ...child, isComplete: true }));
  return { ...step, isComplete: true, subagent: { ...step.subagent, status: "stopped", steps: nested } };
}

function settleSteps<T extends { steps?: SearchStep[] }>(holder: T): T {
  // A call that was still being written never ran, so it is not kept.
  if (holder.steps?.some((step) => step.type === "tool_call" || step.liveArgs)) {
    holder = { ...holder, steps: holder.steps.filter((step) => step.type !== "tool_call") };
  }
  if (!holder.steps?.some((step) => (step.image && UNFINISHED_IMAGE.has(step.image.status)) || isOpenPrompt(step) || isUnfinishedSubagent(step))) return holder;
  return {
    ...holder,
    steps: holder.steps.map((step) => {
      if (step.image && UNFINISHED_IMAGE.has(step.image.status)) {
        return { ...step, isComplete: true, image: { ...step.image, status: "cancelled" as const, queuePosition: undefined } };
      }
      if (isOpenPrompt(step)) return closePrompt(step);
      return isUnfinishedSubagent(step) ? settleSubagent(step) : step;
    }),
  };
}

/** A reply still spinning, waiting on a prompt, or still blank when the app closed was cut short; it says so and can be resumed. */
function markInterrupted(message: Message, waiting: boolean): Message {
  if (message.role !== "assistant" || message.failed || message.stopped || message.interrupted) return message;
  const spinning = waiting || (message.steps?.some((step) => !step.isComplete) ?? false);
  const blank = !message.content?.trim() && !message.textContent?.trim() && !(message.steps && message.steps.length > 0);
  if (!spinning && !blank) return message;
  return {
    ...message,
    interrupted: true,
    ...(message.steps ? { steps: message.steps.map((step) => (step.isComplete ? step : { ...step, isComplete: true })) } : {}),
  };
}

/** A message, its versions, and every conversation stashed behind them, which a version switch puts back on screen. */
function settleMessage(message: Message): Message {
  let settled = settleTail(settleSteps(message));
  if (settled.versions) {
    const versions = settled.versions.map((version) => settleTail(settleSteps(version)));
    if (versions.some((version, index) => version !== settled.versions?.[index])) settled = { ...settled, versions };
  }
  if (settled.fold?.status === "running") {
    settled = { ...settled };
    delete settled.fold;
  }
  return settled;
}

function settleTail<T extends { tail?: Message[] }>(holder: T): T {
  const tail = holder.tail?.map(settleMessage);
  return tail?.some((message, index) => message !== holder.tail?.[index]) ? { ...holder, tail } : holder;
}

/** Messages settled on load, which still look unfinished on disk until they are saved. */
const settledOnLoad = new WeakSet<Message>();

/** A conversation as it should look when the app opens. Nothing can be running yet: a turn or a
 * fold cut short by quitting would otherwise spin forever. */
export function settleSession(session: ChatSession): ChatSession {
  const messages = session.messages?.map((message, index) => {
    const settled = settleMessage(message);
    const shown = index === session.messages.length - 1 ? markInterrupted(settled, Boolean(message.steps?.some(isOpenPrompt))) : settled;
    if (shown !== message) settledOnLoad.add(shown);
    return shown;
  });
  const changed = messages?.some((message, index) => message !== session.messages[index]);

  return {
    ...session,
    isGenerating: false,
    ...(changed ? { messages } : {}),
  };
}

const NO_MESSAGES: Message[] = [];

/** A chat with its messages left on disk. An empty chat has none to leave, so it counts as loaded. */
export function withoutMessages(session: ListedChat, count: number): ChatSession {
  const { messageCount: _stored, failed: listedFailed, ...fields } = session;
  const failed = session.messages?.length ? session.messages.at(-1)!.failed : listedFailed;
  const listed = { ...fields, ...(failed ? { failed: true } : {}), messages: NO_MESSAGES, isGenerating: false };
  return count > 0 ? { ...listed, unloaded: true, messageCount: count } : listed;
}

/** What a conversation stores beside its messages. */
function chatFields(session: ChatSession) {
  return {
    id: session.id,
    title: session.title,
    updatedAt: session.updatedAt,
    workspaceId: session.workspaceId,
    plan: session.plan ?? null,
    generation: session.generation ?? null,
    isOutOfContext: Boolean(session.isOutOfContext),
    pinned: Boolean(session.pinned),
    compaction: session.compaction ?? null,
    view: session.view ?? null,
  };
}

const stripRuntimeFields = (session: ChatSession) => ({ ...chatFields(session), messages: session.messages });

/** The messages that differ from the version on disk. Null when some were removed or moved, which takes a full save. */
function changedMessages(previous: ChatSession, session: ChatSession): ChangedMessagesSave["changed"] | null {
  if (session.messages.length < previous.messages.length) return null;
  const changed: ChangedMessagesSave["changed"] = [];
  for (const [position, message] of session.messages.entries()) {
    const stored = previous.messages[position];
    if (stored && stored.id !== message.id) return null;
    if (stored !== message || settledOnLoad.has(message)) changed.push({ position, message });
  }
  return changed;
}

/** The reply still being written, which search leaves out until it is finished. */
function liveMessageId(session: ChatSession): string | null {
  const last = session.messages.at(-1);
  return session.isGenerating && last?.role === "assistant" ? last.id : null;
}

async function readChat(id: string, preview: boolean): Promise<ChatPreview | null> {
  const result = await window.draggy!.db.loadChat(id, preview);
  if (!result?.success) throw new Error(result?.error ?? uiText("databaseNoResult"));
  return result.chat ? { session: settleSession(result.chat), whole: !result.attachmentsLeftOut } : null;
}

/** Saved settings, or null when the text is damaged. */
export function parseSettings(text: string): Partial<AppSettings> | null {
  const parsed = safeJsonParse<Partial<AppSettings>>(text);
  return typeof parsed === "object" && !Array.isArray(parsed) ? parsed : null;
}

/** The database answers a refused write with `success: false` and does not throw, so the answer has to be read. */
function requireSuccess(result: { success: boolean; error?: string } | undefined): void {
  if (!result?.success) throw new Error(result?.error ?? uiText("databaseNoResult"));
}

/** `written` is what a write to the window's own storage answered: false once that is full. */
export function requireLocalWrite(written: boolean): void {
  if (!written) throw new Error(uiText("windowStorageFull"));
}

const sqliteBackend: StorageBackend = {
  kind: "sqlite",

  async loadSessions() {
    const result = await window.draggy!.db.loadChats();
    if (!result?.success || !result.chats) throw new Error(result?.error ?? uiText("databaseNoResult"));
    return result.chats.map((chat) =>
      chat.messages ? settleSession({ ...chat, messages: chat.messages }) : withoutMessages(chat, chat.messageCount ?? 0),
    );
  },

  async loadSession(id) {
    return (await readChat(id, false))?.session ?? null;
  },

  previewSession: (id) => readChat(id, true),

  async saveSession(session, previous) {
    const db = window.draggy!.db;
    if (session.unloaded) {
      const result = await db.saveMessages({ chat: chatFields(session), changed: [], count: session.messageCount ?? 0, live: null });
      if (!result?.stale) return { ok: Boolean(result?.success), reason: result?.error ?? uiText("databaseNoResult") };
      // The transcript on disk is not the one listed, so it is read and kept: writing this copy would erase it.
      const stored = await sqliteBackend.loadSession(session.id);
      if (!stored) return { ok: false, reason: uiText("databaseNoResult") };
      session = { ...stored, ...chatFields(session) } as ChatSession;
      previous = undefined;
    }
    const changed = previous && !previous.unloaded && changedMessages(previous, session);
    const partial = changed
      ? await db.saveMessages({ chat: chatFields(session), changed, count: session.messages.length, live: liveMessageId(session) })
      : { success: false, stale: true };
    const result = partial?.stale ? await db.saveChat(stripRuntimeFields(session)) : partial;
    if (result?.success) for (const message of session.messages) settledOnLoad.delete(message);
    return {
      ok: Boolean(result?.success),
      reason: result?.error ?? uiText("databaseNoResult"),
    };
  },

  async deleteSession(id) {
    requireSuccess(await window.draggy!.db.deleteChat(id));
  },

  async deleteSessions(ids) {
    requireSuccess(await window.draggy!.db.deleteChats(ids));
  },

  async clearSessions() {
    requireSuccess(await window.draggy!.db.clearChats());
  },

  async searchSessions(query) {
    const result = await window.draggy!.db.searchChats(query);
    if (!result?.success) {
      logRendererEvent("storage", "WARN", "chat search failed", { reason: result?.error ?? "no result" });
      return [];
    }
    return result.results ?? [];
  },

  async loadSettings() {
    const result = await window.draggy!.db.get(SETTINGS_KEY);
    requireSuccess(result);
    if (!result.value) return null;
    // The backend sets damaged settings aside and answers none, so this only guards what it let through.
    const parsed = parseSettings(result.value);
    if (parsed === null) throw new Error("the stored settings are damaged");
    return parsed;
  },

  async saveSettings(settings) {
    requireSuccess(await window.draggy!.db.set(SETTINGS_KEY, JSON.stringify(settings)));
  },
};

function readLocalSessions(): ChatSession[] {
  const raw = localStorage.getItem(CHATS_KEY);
  if (!raw) return [];

  const parsed = safeJsonParse<ChatSession[]>(raw);
  if (!Array.isArray(parsed)) return [];

  return parsed.map(settleSession);
}

function writeLocalSessions(sessions: ChatSession[]): boolean {
  return writeLocalStorage(
    CHATS_KEY,
    JSON.stringify(sessions.map(stripRuntimeFields)),
  );
}

const localStorageBackend: StorageBackend = {
  kind: "localStorage",

  async loadSessions() {
    return readLocalSessions();
  },

  async loadSession(id) {
    return readLocalSessions().find((session) => session.id === id) ?? null;
  },

  async previewSession(id) {
    const session = await localStorageBackend.loadSession(id);
    return session && { session, whole: true };
  },

  async saveSession(session) {
    const sessions = readLocalSessions().filter((entry) => entry.id !== session.id);
    const ok = writeLocalSessions([session, ...sessions]);
    return {
      ok,
      reason: ok ? "" : uiText("windowStorageFull"),
    };
  },

  async deleteSession(id) {
    requireLocalWrite(writeLocalSessions(readLocalSessions().filter((entry) => entry.id !== id)));
  },

  async deleteSessions(ids) {
    requireLocalWrite(writeLocalSessions(readLocalSessions().filter((entry) => !ids.includes(entry.id))));
  },

  async clearSessions() {
    localStorage.removeItem(CHATS_KEY);
  },

  async searchSessions(query) {
    const term = query.trim().toLowerCase();
    if (!term) return [];

    const hits: ChatSearchHit[] = [];
    for (const session of readLocalSessions()) {
      for (const message of session.messages) {
        const body = (message.textContent ?? message.content ?? "").toLowerCase();
        const at = body.indexOf(term);
        if (at === -1) continue;

        hits.push({
          chatId: session.id,
          messageId: message.id,
          title: session.title,
          excerpt: (message.textContent ?? message.content ?? "").slice(
            Math.max(0, at - 40),
            at + 120,
          ),
        });
        break;
      }
    }

    return hits.slice(0, 50);
  },

  async loadSettings() {
    const raw = localStorage.getItem(SETTINGS_KEY);
    return raw ? safeJsonParse<Partial<AppSettings>>(raw) : null;
  },

  async saveSettings(settings) {
    requireLocalWrite(writeLocalStorage(SETTINGS_KEY, JSON.stringify(settings)));
  },
};

/** Chosen on each call: a built bundle can run this module before the bridge installs `window.draggy`. */
export function storageBackend(): StorageBackend {
  return window.draggy?.db ? sqliteBackend : localStorageBackend;
}

export interface MigrationReport {
  ran: boolean;
  imported: number;
  error?: string;
}

/** The local copies the database lacks, or holds an older version of. */
export function sessionsToMerge(local: ChatSession[], stored: Pick<ChatSession, "id" | "updatedAt">[]): ChatSession[] {
  const storedAt = new Map(stored.map((session) => [session.id, session.updatedAt]));
  return local.filter((session) => {
    const at = storedAt.get(session.id);
    return at === undefined || at < session.updatedAt;
  });
}

/** Moves chats left in localStorage, by an old install or by a build that wrote there by mistake, into
 * the database. The local copy goes only once every chat due has been written. */
export async function migrateFromLocalStorage(): Promise<MigrationReport> {
  const db = window.draggy?.db;
  if (!db) return { ran: false, imported: 0 };

  try {
    const flag = await db.get(MIGRATION_FLAG);
    // Unread is not "not moved yet": the window's copy may be older than the one in the database.
    if (flag?.success && flag.value !== "done") {
      const settings = localStorage.getItem(SETTINGS_KEY);
      if (settings && parseSettings(settings)) await db.set(SETTINGS_KEY, settings);
      await db.set(MIGRATION_FLAG, "done");
    }

    const local = readLocalSessions();
    if (local.length === 0) return { ran: false, imported: 0 };

    const stored = await db.loadChats();
    if (!stored?.success) throw new Error(stored?.error ?? uiText("databaseNoResult"));

    const due = sessionsToMerge(local, stored.chats ?? []);
    const imported = due.length > 0 ? ((await db.importSessions(due.map(stripRuntimeFields)))?.imported ?? 0) : 0;
    if (imported < due.length) return { ran: true, imported, error: `${due.length - imported} of ${due.length} chats were not written` };

    localStorage.removeItem(CHATS_KEY);
    return { ran: true, imported };
  } catch (error) {
    return {
      ran: false,
      imported: 0,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

const SAVE_DELAY_MS = 700;
/** Text a reply adds, which a crash loses at most this much of. A save writes the whole reply, so a long one waits
 * longer. */
const STREAM_SAVE_DELAY_MS = 500;
const LONG_STREAM_SAVE_DELAY_MS = 2000;
const LONG_REPLY_CHARS = 64 * 1024;

function streamSaveDelay(session: ChatSession): number {
  const isShort = storageBackend().kind === "sqlite" && JSON.stringify(session.messages.at(-1) ?? null).length <= LONG_REPLY_CHARS;
  return isShort ? STREAM_SAVE_DELAY_MS : LONG_STREAM_SAVE_DELAY_MS;
}

type SaveFailure = (session: ChatSession, reason: string) => void;

interface QueuedSave {
  session: ChatSession;
  onFailure?: SaveFailure;
}

const pending = new Map<string, QueuedSave & { timer: ReturnType<typeof setTimeout>; dueAt: number }>();
/** The last write or delete sent for each conversation. `done` never rejects. */
const inFlight = new Map<string, { session?: ChatSession; done: Promise<unknown> }>();
/** The last clear of every conversation, which later writes wait for. */
let clearing: Promise<unknown> = Promise.resolve();
/** The version of each conversation known to be on disk, so a flush skips it. */
const written = new Map<string, ChatSession>();
/** Versions written without their messages while those were read, each with the full version it stands for. */
const adopted = new WeakMap<ChatSession, ChatSession>();

/** Runs `step` after the last write or delete of conversation `id`, so the one sent last lands last. */
function afterLast<T>(id: string, step: () => Promise<T>, session?: ChatSession): Promise<T> {
  const run = Promise.all([inFlight.get(id)?.done, clearing]).then(step);
  const done: Promise<unknown> = Promise.allSettled([run]).then(() => {
    if (inFlight.get(id)?.done === done) inFlight.delete(id);
  });
  inFlight.set(id, { session, done });
  return run;
}

function writeSession({ session, onFailure }: QueuedSave): Promise<boolean> {
  return afterLast(session.id, () => storageBackend().saveSession(session, written.get(session.id)), session)
    .then((result) => {
      if (result.ok) {
        written.set(session.id, adopted.get(session) ?? session);
      } else {
        logRendererEvent("storage", "ERROR", "save failed", { reason: result.reason, sessionId: session.id });
        onFailure?.(session, result.reason);
      }
      return result.ok;
    })
    .catch((error: unknown) => {
      const reason = error instanceof Error ? error.message : String(error);
      logRendererEvent("storage", "ERROR", "save threw", { reason, sessionId: session.id });
      onFailure?.(session, reason);
      return false;
    });
}

/** Writes the newest version soon after the first unsaved change; `streaming` marks one that only added text.
 * Later changes never push the write back, or a streaming reply would not be saved until it ends. */
export function queueSessionSave(session: ChatSession, onFailure?: SaveFailure, streaming = false): void {
  if (session.temporary) return;
  const queued = pending.get(session.id);
  // The queued save takes the newest text along, so a reply is measured once per save and not once per chunk.
  const delay = !streaming ? SAVE_DELAY_MS : queued ? LONG_STREAM_SAVE_DELAY_MS : streamSaveDelay(session);
  const dueAt = Date.now() + delay;
  if (queued && queued.dueAt <= dueAt) {
    pending.set(session.id, { ...queued, session, onFailure });
    return;
  }
  if (queued) clearTimeout(queued.timer);

  const timer = setTimeout(() => {
    const due = pending.get(session.id);
    pending.delete(session.id);
    if (due) void writeSession(due);
  }, delay);

  pending.set(session.id, { session, onFailure, timer, dueAt });
}

/** Conversations as they were loaded from disk, which a flush has no need to write back. */
export function markSessionsSaved(sessions: ChatSession[]): void {
  for (const session of sessions) written.set(session.id, session);
}

/** Reads a conversation once the writes already sent for it have landed. */
export function loadStoredSession(id: string): Promise<ChatSession | null> {
  return afterLast(id, () => storageBackend().loadSession(id));
}

/** The chat to show while large attachments are still on disk. */
export function loadStoredPreview(id: string): Promise<ChatPreview | null> {
  return afterLast(id, () => storageBackend().previewSession(id));
}

/** Tells the saves that `loaded` is `listed` with its messages, so they are neither lost nor written back. */
export function adoptLoadedMessages(listed: ChatSession, loaded: ChatSession): void {
  if (written.get(loaded.id) === listed) written.set(loaded.id, loaded);
  const sent = inFlight.get(loaded.id)?.session;
  if (sent?.unloaded) adopted.set(sent, sent === listed ? loaded : { ...sent, messages: loaded.messages, unloaded: undefined, messageCount: undefined });
  const queued = pending.get(loaded.id);
  if (queued?.session !== listed) return;
  pending.set(loaded.id, { ...queued, session: loaded });
  // A copy, because the fields still have to be written: only the messages are known to match the disk.
  written.set(loaded.id, { ...loaded });
}

/** Whether this very version of a conversation is on disk, with no write of it under way. */
export function isSessionSaved(session: ChatSession): boolean {
  return written.get(session.id) === session && !pending.has(session.id) && !inFlight.has(session.id);
}

/** Writes every queued save now, and any of `sessions` never written, then waits for the writes
 * still under way. A queued save wins over `sessions`, which can lag a render behind. */
export async function flushSessionSaves(sessions: ChatSession[] = []): Promise<void> {
  const due = new Map<string, QueuedSave>();

  for (const [id, { session, onFailure, timer }] of pending) {
    clearTimeout(timer);
    due.set(id, { session, onFailure });
  }
  pending.clear();

  for (const session of sessions) {
    if (session.temporary) continue;
    const known =
      due.has(session.id) ||
      written.get(session.id) === session ||
      inFlight.get(session.id)?.session === session;
    if (!known) due.set(session.id, { session });
  }

  const writes = [...due.values()].map(writeSession);
  await Promise.all([...writes, ...[...inFlight.values()].map(({ done }) => done), clearing]);
}

/** Drops a queued save. Returns once the writes already sent for it have landed. */
export function cancelSessionSave(id: string): Promise<unknown> {
  const queued = pending.get(id);
  if (queued) clearTimeout(queued.timer);
  pending.delete(id);
  written.delete(id);
  return Promise.resolve(inFlight.get(id)?.done);
}

/** Deletes a conversation once its writes already sent have landed, so none can bring it back. */
export function deleteStoredSession(id: string): Promise<void> {
  void cancelSessionSave(id);
  return afterLast(id, () => storageBackend().deleteSession(id));
}

/** Deletes these conversations in one step once their writes already sent have landed. */
export function deleteStoredSessions(ids: string[]): Promise<void> {
  const landed = ids.map(cancelSessionSave);
  const run = Promise.all([clearing, ...landed]).then(() => storageBackend().deleteSessions(ids));
  // Later writes of each wait for the delete.
  for (const id of ids) void afterLast(id, () => run);
  return run;
}

/** Deletes every conversation once the writes already sent have landed. */
export function clearStoredSessions(): Promise<void> {
  for (const id of [...pending.keys()]) void cancelSessionSave(id);
  written.clear();
  const run = Promise.all([clearing, ...[...inFlight.values()].map(({ done }) => done)]).then(() =>
    storageBackend().clearSessions(),
  );
  clearing = Promise.allSettled([run]);
  return run;
}

// @vitest-environment jsdom
// The renderer half of shared/fixtures/storage/ops-chat-state.json: what it sends is what the Rust runner saves.
import fs from "node:fs";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { createDraggyApi, type IpcLike } from "../platform/draggyApi";
import { flushSessionSaves, migrateFromLocalStorage, queueSessionSave, CHATS_KEY } from "../storage";
import type { ChatMetaPatch, ChatSession, StoredQueueItem } from "../types";

const FILE = path.resolve(import.meta.dirname, "../../../shared/fixtures/storage/ops-chat-state.json");

interface ChatStateCase {
  name: string;
  input: { session?: ChatSession; localStorage?: ChatSession[]; ops: { call: string; args?: unknown[] }[] };
  expected: unknown[];
}

type DraggyApi = NonNullable<Window["draggy"]>;

/** The fixture ops the window sends itself: the bridge call for each and the channel the Rust handler serves. */
const RENDERER_OPS: Record<string, { channel: string; send: (api: DraggyApi, args: unknown[]) => Promise<unknown> }> = {
  patchChatMeta: {
    channel: "chats:patch-meta",
    send: (api, args) => api.chats.patchMeta(args[0] as string, args[1] as ChatMetaPatch),
  },
  importQueues: {
    channel: "chats:queues-import",
    send: (api, args) => api.chats.importQueues(args[0] as Record<string, StoredQueueItem[]>),
  },
  loadQueues: { channel: "chats:queues-load", send: (api) => api.chats.loadQueues() },
};

function installBridge() {
  const sent: { saved: unknown[]; imported: unknown[] } = { saved: [], imported: [] };
  (window as unknown as { draggy: unknown }).draggy = {
    db: {
      loadChats: async () => ({ success: true, chats: [] }),
      saveChat: async (session: unknown) => {
        sent.saved.push(session);
        return { success: true };
      },
      importSessions: async (sessions: unknown[]) => {
        sent.imported.push(...sessions);
        return { success: true, imported: sessions.length };
      },
      get: async () => ({ value: "done" }),
      set: async () => ({ success: true }),
    },
  };
  return sent;
}

afterEach(() => {
  delete (window as unknown as { draggy?: unknown }).draggy;
  localStorage.clear();
});

describe("chat state fixtures", () => {
  const { cases } = JSON.parse(fs.readFileSync(FILE, "utf8")) as { cases: ChatStateCase[] };

  for (const c of cases.filter((entry) => entry.input.session)) {
    it(`${c.name}: the renderer sends the saved payload`, async () => {
      const sent = installBridge();
      queueSessionSave(c.input.session as ChatSession);
      await flushSessionSaves();
      expect(sent.saved).toEqual([c.input.ops[0].args?.[0]]);
    });
  }

  for (const fixture of cases.filter((entry) => entry.input.ops.some((op) => op.call in RENDERER_OPS))) {
    it(`${fixture.name}: the bridge sends each op to the Rust channel and hands back its answer`, async () => {
      const sent: unknown[][] = [];
      const ops = fixture.input.ops.map((op, index) => ({ ...op, answer: fixture.expected[index] })).filter((op) => op.call in RENDERER_OPS);
      let answer: unknown;
      const ipc: IpcLike = {
        invoke: async (channel, ...args) => {
          sent.push([channel, ...args]);
          return answer;
        },
        send: () => {},
        on: () => {},
        removeListener: () => {},
      };
      const api = createDraggyApi(ipc);
      for (const op of ops) {
        answer = op.answer;
        await expect(RENDERER_OPS[op.call].send(api, op.args ?? [])).resolves.toEqual(op.answer);
      }
      expect(sent).toEqual(ops.map((op) => [RENDERER_OPS[op.call].channel, ...(op.args ?? [])]));
    });
  }

  for (const c of cases.filter((entry) => entry.input.localStorage)) {
    it(`${c.name}: the move from localStorage sends the imported payload`, async () => {
      const sent = installBridge();
      localStorage.setItem(CHATS_KEY, JSON.stringify(c.input.localStorage));
      await migrateFromLocalStorage();
      expect(sent.imported).toEqual(c.input.ops[0].args?.[0]);
      expect(localStorage.getItem(CHATS_KEY)).toBeNull();
    });
  }
});

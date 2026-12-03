// @vitest-environment jsdom
// The renderer half of shared/fixtures/storage/ops-chat-state.json: what it sends is what the Rust runner saves.
import fs from "node:fs";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { flushSessionSaves, migrateFromLocalStorage, queueSessionSave, CHATS_KEY } from "../storage";
import type { ChatSession } from "../types";

const FILE = path.resolve(import.meta.dirname, "../../../shared/fixtures/storage/ops-chat-state.json");

interface ChatStateCase {
  name: string;
  input: { session?: ChatSession; localStorage?: ChatSession[]; ops: { call: string; args?: unknown[] }[] };
}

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

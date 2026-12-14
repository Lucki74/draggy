import { USER_MEMORY_DB_KEY, applyChange, projectMemoryDbKey, type Memory, type MemoryReply, type MemoryScope, type MemoryWrite } from "../../project/autoMemory";

/** `memory:change` over rows kept by key, as the app's serializer writes them: a seed only into a scope with no row,
 * a change only to a list it could read. `unreadable` keys fail as a database read does. */
export function memoryChannel(rows: Map<string, string>, unreadable: Set<string> = new Set()) {
  return {
    change: async ({ scope, workspaceId, write }: { scope: MemoryScope; workspaceId?: string; write: MemoryWrite }): Promise<MemoryReply> => {
      const key = scope === "user" ? USER_MEMORY_DB_KEY : projectMemoryDbKey(workspaceId ?? "");
      if (unreadable.has(key)) return { success: false, error: "The memories could not be read or saved." };
      const raw = rows.get(key);
      const current: Memory[] | null = raw === undefined ? null : (JSON.parse(raw) as Memory[]);
      if ("seed" in write) {
        if (current) return { success: true, memories: current };
        rows.set(key, JSON.stringify(write.seed));
        return { success: true, memories: write.seed };
      }
      const next = applyChange(current ?? [], write.change, scope);
      if (next.refusal) return { success: false, refusal: next.refusal, memories: current ?? [] };
      rows.set(key, JSON.stringify(next.memories));
      return { success: true, memories: next.memories };
    },
  };
}

import type { McpServerConfig } from "../types";

type McpApi = NonNullable<NonNullable<Window["draggy"]>["mcp"]>;
type Program = Pick<McpServerConfig, "url" | "package" | "command" | "args">;

const isSame = (one: Program, other: Program) =>
  (["url", "package", "command"] as const).every((field) => (one[field] ?? "") === (other[field] ?? "")) &&
  (!one.command || (one.args ?? []).join("\n") === (other.args ?? []).join("\n"));

/** Whether `id` is `wanted`, or `wanted` with the number that a taken id gets. */
const isNumbered = (id: string, wanted: string) =>
  id === wanted || (id.startsWith(`${wanted}-`) && /^\d+$/.test(id.slice(wanted.length + 1)));

/** Saves a new server under `wanted`, or under that id with a number when another server has it. With `once`, a server
 * that is already there under one of those ids is left as it is, with its settings and keys. */
export async function addServer(api: McpApi, wanted: string, entry: McpServerConfig, { once = false } = {}) {
  const [saved, listed] = await Promise.all([api.config(), api.catalogue()]);
  if (saved.success === false) return { success: false, error: saved.error };

  const taken = new Map<string, Program>(listed.servers.map((server) => [server.id, server]));
  for (const [id, config] of Object.entries(saved.config)) taken.set(id, { ...taken.get(id), ...config });

  const isThere = [...taken].some(([id, one]) => isNumbered(id, wanted) && isSame(one, entry));
  if (once && isThere) return { success: true };

  let id = wanted;
  for (let number = 2; taken.has(id); number += 1) id = `${wanted}-${number}`;
  return api.save(id, { ...entry, isNew: true });
}

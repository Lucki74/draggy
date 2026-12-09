import { registerTools } from "./registry";
import type { ToolSpec } from "./registry";
import {
  changeMemories,
  loadMemories,
  REFUSALS,
  renderMemoryList,
  type MemoryChange,
  type MemoryScope,
} from "../project/autoMemory";

/** The save_memory tool: keeps a short Markdown page across chats, about the user or the open project. */

function optional(value: unknown): string | undefined {
  return value === undefined || value === null ? undefined : String(value);
}

function parseChange(args: Record<string, unknown>): { change?: MemoryChange; error?: string } {
  const action = String(args.action ?? "");
  const id = String(args.id ?? "").trim();
  const title = optional(args.title);
  const body = optional(args.text);
  const topic = optional(args.topic);

  if (action === "add") return { change: { action, title: title ?? "", body: body ?? "", topic } };
  if (action === "replace" && id) return { change: { action, id, title, body, topic } };
  if (action === "remove" && id) return { change: { action, id } };
  return { error: "Use action add with a title and text, or replace and remove with an id." };
}

const saveMemory: ToolSpec = {
  name: "save_memory",
  group: "memory",
  description:
    "Keep a memory the user would want in later chats: who they are, their interests and passions, their work, their goals, how they like answers, or a fact about the project. Scope user is about the person, project is about the folder open now. Each memory is a title and a few lines of Markdown. Never store secrets.",
  parameters: {
    scope: {
      type: "string",
      description: 'Where the memory goes: "user" or "project".',
    },
    action: {
      type: "string",
      description: 'What to do: "list" every memory in the scope, "add" a new one, "replace" one by id, or "remove" one by id.',
    },
    id: {
      type: "string",
      description: 'The memory id shown in brackets, such as "m2". Needed for replace and remove.',
    },
    title: {
      type: "string",
      description: "A short title, such as \"Plays jazz guitar\". Needed for add.",
    },
    text: {
      type: "string",
      description: "The memory in Markdown, a few lines at most. Needed for add.",
    },
    topic: {
      type: "string",
      description: "User scope only: one or two words that group related memories, such as interests, work or music. Leave it out for general facts.",
    },
  },
  required: ["scope", "action"],
  usage: '{"scope": "user", "action": "add", "topic": "interests", "title": "Plays jazz guitar", "text": "Has played for ten years and is learning bebop."}',
  available: (environment) => environment.memory !== false,
  annotations: {
    readOnly: false,
    readOnlyHint: false,
    destructive: false,
    destructiveHint: false,
    idempotent: false,
    idempotentHint: false,
    openWorld: false,
    openWorldHint: false,
  },
  run: async (args, ctx) => {
    if (ctx.permissionMode === "plan") return "TOOL RESULT (save_memory): Plan mode does not save memories. Say what to save instead.";

    const scope = String(args.scope ?? "") as MemoryScope;
    if (scope !== "user" && scope !== "project") {
      return 'TOOL RESULT (save_memory): Scope must be "user" or "project".';
    }
    if (scope === "project" && !(ctx.workspaceId && ctx.projectRoot)) {
      return "TOOL RESULT (save_memory): Project memories need an open folder. Save a user memory instead.";
    }

    if (String(args.action ?? "") === "list") {
      const memories = await loadMemories(scope, ctx.workspaceId);
      return memories.length
        ? `TOOL RESULT (save_memory): All ${scope} memories, including any the prompt did not show:

${renderMemoryList(memories)}`
        : `TOOL RESULT (save_memory): No ${scope} memories yet.`;
    }

    const parsed = parseChange(args);
    if (!parsed.change) return `TOOL RESULT (save_memory): ${parsed.error}`;
    const change = parsed.change;

    ctx.pushStep({
      id: ctx.newId(),
      type: "memory",
      content: `${ctx.t("savingMemory")} **${scope}**: ${change.action === "remove" ? change.id : ("title" in change && change.title ? change.title : "id" in change ? change.id : "")}`,
      isComplete: true,
    });

    const result = await changeMemories(scope, ctx.workspaceId, change);
    if (result.refusal) return `TOOL RESULT (save_memory): ${REFUSALS[result.refusal]}`;
    if (!result.saved) return "TOOL RESULT (save_memory): The memory could not be saved. Tell the user.";
    return `TOOL RESULT (save_memory): Saved to ${scope} memories. The user can see and edit them in Settings, Memory.`;
  },
};

const SEARCH_CHATS_DEFAULT = 5;
const SEARCH_CHATS_MAX = 20;
const SEARCH_CHATS_CHARS = 6000;
const SNIPPET_CHARS = 240;

/** The search_chats tool: full-text recall over the user's earlier conversations. */
export const searchChats: ToolSpec = {
  name: "search_chats",
  group: "memory",
  description:
    "Search the user's earlier chats by words. Use it when they refer to something discussed before. Returns chat title, id and a short snippet for each match.",
  parameters: {
    query: { type: "string", description: "Words to look for in past messages." },
    limit: { type: "integer", description: `How many chats to return, ${SEARCH_CHATS_DEFAULT} by default, at most ${SEARCH_CHATS_MAX}.` },
  },
  required: ["query"],
  usage: '{"query": "ingress controller", "limit": 5}',
  annotations: {
    readOnly: true,
    readOnlyHint: true,
    destructive: false,
    destructiveHint: false,
    idempotent: true,
    idempotentHint: true,
    openWorld: false,
    openWorldHint: false,
  },
  run: async (args, ctx) => {
    const query = String(args.query ?? "").trim();
    if (!query) return "TOOL RESULT (search_chats): Give some words to search for.";
    const asked = Math.floor(Number(args.limit));
    const limit = Number.isFinite(asked) && asked > 0 ? Math.min(asked, SEARCH_CHATS_MAX) : SEARCH_CHATS_DEFAULT;

    const { storageBackend } = await import("../storage");
    const hits = await storageBackend().searchSessions(query);
    const seen = new Set<string>();
    const lines: string[] = [];
    let size = 0;
    for (const hit of hits) {
      if (hit.chatId === ctx.chatId || seen.has(hit.chatId)) continue;
      seen.add(hit.chatId);
      const snippet = hit.excerpt.replace(/\s+/g, " ").trim().slice(0, SNIPPET_CHARS);
      const line = `- "${hit.title}" (chat ${hit.chatId}): ${snippet}`;
      if (size + line.length > SEARCH_CHATS_CHARS) break;
      size += line.length;
      lines.push(line);
      if (lines.length >= limit) break;
    }
    if (lines.length === 0) return `TOOL RESULT (search_chats): No other chat matches "${query}".`;
    return `TOOL RESULT (search_chats): ${lines.length} chat(s) match "${query}":\n${lines.join("\n")}`;
  },
};

export const MEMORY_TOOLS: ToolSpec[] = [saveMemory, searchChats];

export function registerMemoryTools(): void {
  registerTools(MEMORY_TOOLS);
}

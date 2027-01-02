import { forkAt } from "../chat/fork";
import type { TaskManager } from "../agent/taskManager";
import type { ToolEnvironment } from "../tools/registry";
import type { ChatSession, PermissionRule } from "../types";

export interface CompareEntry {
  chatId: string;
  model: string;
}

export const MAX_COMPARED = 4;

/** One ordinary chat per model, copied from `from` and sent the same prompt; the task manager's
 * line runs local models one at a time. */
export function startCompare(input: {
  from: ChatSession | undefined;
  workspaceId: string;
  /** The tools of the source chat's project, so switching projects mid-compare changes nothing. */
  environment: ToolEnvironment;
  models: string[];
  prompt: string;
  /** The user's permission rules, so a "Never allow" still holds in a column. */
  rules: PermissionRule[];
  label: (model: string) => string;
  newId: () => string;
  addSession: (session: ChatSession) => void;
  runs: Pick<TaskManager, "setChatContext" | "send">;
}): CompareEntry[] {
  const { from } = input;
  return input.models.map((model) => {
    const chatId = input.newId();
    const title = `${from?.title || input.prompt.slice(0, 40)} · ${input.label(model)}`;
    const fork = from && from.messages.length > 0 ? forkAt(from, from.messages.length - 1, chatId, title, input.newId) : null;
    const session: ChatSession = fork?.session ?? { id: chatId, title, messages: [], updatedAt: Date.now(), isGenerating: false };
    // Saved on the chat, so opening it later puts its own model back, not the one it was copied from.
    const workspaceId = session.workspaceId ?? input.workspaceId;
    input.addSession({ ...session, workspaceId, generation: { ...session.generation, model } });
    input.runs.setChatContext(chatId, {
      workspaceId,
      environment: input.environment,
      model,
      // Up to four columns run at once with nobody watching, so they only read and never wait on the user.
      permission: { mode: "plan", grants: [], rules: input.rules },
      unattended: true,
      endsWithTurn: true,
      onEnded: (_chat, outcome) => {
        if (!outcome.continuing) input.runs.setChatContext(chatId, null);
      },
    });
    input.runs.send(chatId, input.prompt);
    return { chatId, model };
  });
}

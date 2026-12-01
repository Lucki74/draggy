import { providerOf } from "../ai/providers";
import { forkAt } from "../chat/fork";
import type { TaskManager } from "../agent/taskManager";
import type { ChatSession, ProviderInstance } from "../types";

export interface CompareEntry {
  chatId: string;
  model: string;
}

export const MAX_COMPARED = 4;

/** True for a provider's model that runs elsewhere; the built-in engine and local servers share this machine. */
export function isCloudModel(model: string, instances: Pick<ProviderInstance, "id" | "kind">[]): boolean {
  const id = providerOf(model);
  const kind = id === null ? undefined : instances.find((instance) => instance.id === id)?.kind;
  return kind !== undefined && kind !== "local";
}

/** One ordinary chat per model, copied from `from` and sent the same prompt; the task manager's
 * line runs local models one at a time. */
export function startCompare(input: {
  from: ChatSession | undefined;
  workspaceId: string;
  models: string[];
  prompt: string;
  isCloud: (model: string) => boolean;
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
    const session = fork?.session ?? { id: chatId, title, messages: [], updatedAt: Date.now(), isGenerating: false };
    input.addSession({ ...session, workspaceId: session.workspaceId ?? input.workspaceId });
    input.runs.setChatContext(chatId, { model, cloud: input.isCloud(model) });
    input.runs.send(chatId, input.prompt);
    return { chatId, model };
  });
}

import { warmModel } from "../llama";
import { installedMatch } from "../embedModel";
import { isRemote } from "../ai/providers";
import { KEEP_ALIVE } from "./constants";
import { logSwallow } from "../logger";

export { installedMatch };

export interface TalkPlanInput {
  /** The model the user pinned under Settings, Talk. Empty means the chat model. */
  override?: string;
  /** The chat model, chosen on setup's Local model step or later in a chat. */
  chatModel: string;
  installed: readonly string[];
}

/** The model Talk answers with: the pinned one, else the chat model. Empty when neither is usable:
 * Talk downloads no model of its own. */
export function planTalkModel(input: TalkPlanInput): string {
  for (const wanted of [input.override, input.chatModel]) {
    const name = wanted?.trim() ?? "";
    if (!name) continue;
    if (isRemote(name)) return name;
    const owned = installedMatch(name, input.installed);
    if (owned) return owned;
  }
  return "";
}

/** Loads the weights before the first question, or the user pays seconds inside their first spoken
 * turn. Failing is harmless; it loads on the real request. */
export async function warmTalkModel(model: string): Promise<void> {
  try {
    await warmModel(model, KEEP_ALIVE);
  } catch (error) {
    logSwallow("voice", error, "the first reply pays for the load instead");
  }
}

import { beginLlamaWork } from "../llama";
import { ggufModelName } from "../ai/engineAdapter";
import { chatEndpoint, isRemote } from "../ai/providers";
import { stripThought } from "../toolParsing";
import { loggedFetch } from "../logger";
import { safeJsonParse } from "../utils";

export interface RoutineDraft {
  name: string;
  prompt: string;
  schedule: string;
}

const DRAFT_TOKENS = 800;
/** Added on a provider, whose model may reason first whatever it is asked. */
const DRAFT_THINKING_TOKENS = 4096;

/** Lists only formats parseSchedule accepts, so the form can read the reply. */
const SYSTEM =
  'You turn a description of a recurring task into a routine. Reply with one JSON object only: {"name": "...", "prompt": "...", "schedule": "..."}.\n' +
  "name: a few words. prompt: the full instruction an assistant follows on each run, without the timing. Write both in the user's language.\n" +
  'schedule: in English, one of "every day at 9:00", "every weekday at 18:30", "every monday at 7:00", "every 3 hours", "every 15 minutes", "hourly", ' +
  "or a five-field cron expression for anything else.";

/** Reads the model's reply, tolerating think blocks and text around the object. */
export function parseRoutineDraft(raw: string): RoutineDraft | null {
  const text = stripThought(raw);
  const parsed = safeJsonParse<Record<string, unknown>>(text.slice(text.indexOf("{"), text.lastIndexOf("}") + 1));
  const field = (key: string) => {
    const value = parsed?.[key];
    return typeof value === "string" ? value.trim() : "";
  };
  const prompt = field("prompt");
  return prompt ? { name: field("name"), prompt, schedule: field("schedule") } : null;
}

/** Asks the model for the draft in one reply, with no tools. Null when it writes something unusable. */
export async function requestRoutineDraft(model: string, sentence: string, signal?: AbortSignal): Promise<RoutineDraft | null> {
  const end = beginLlamaWork(model);
  try {
    const response = await loggedFetch(chatEndpoint(model), {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        model: ggufModelName(model),
        stream: false,
        // Some providers' models refuse any temperature but their own.
        ...(isRemote(model)
          ? { max_tokens: DRAFT_TOKENS + DRAFT_THINKING_TOKENS }
          : { max_tokens: DRAFT_TOKENS, temperature: 0.2, thinking_budget_tokens: 0 }),
        messages: [
          { role: "system", content: SYSTEM },
          { role: "user", content: sentence },
        ],
        chat_template_kwargs: { enable_thinking: false },
        think: false,
      }),
      signal,
    });
    if (!response.ok) return null;
    const reply = safeJsonParse<{ choices?: [{ message?: { content?: string } }] }>(await response.text());
    return parseRoutineDraft(reply?.choices?.[0]?.message?.content?.trim() ?? "");
  } finally {
    end();
  }
}

import { isRemote } from "../ai/providers";
import { isLoadedAt } from "../llama";
import { logSwallow } from "../logger";
import { ratioFor } from "./contextFit";

/** Token counts from the built-in engine's own tokenizer. A provider's model, or an engine not running
 * this model, gets the ratio its last real count gave instead. */

const TOKENIZE_ENDPOINT = "draggy-ai://tokenize";

/** A tokenizer answers in milliseconds; past this the engine is busy and the ratio will do. */
const TOKENIZE_TIMEOUT_MS = 2000;

/** Requests in flight at once, so a long chat counted for the first time does not flood the engine. */
const TOKENIZE_PARALLEL = 8;

/** Counts kept, keyed by model and whole text, so an edit or another model never reuses one. */
const MAX_COUNTED = 2000;
const MAX_COUNTED_CHARS = 4_000_000;

/** More than this in one call is a tokenizer reply of megabytes, so the ratio is used instead. */
const MAX_TOKENIZE_CHARS = 2_000_000;

const counted = new Map<string, number>();
let countedChars = 0;

/** Moves a count to the newest end, so the system prompt and tool definitions used each pass stay kept. */
function remember(key: string, tokens: number): void {
  if (counted.delete(key)) countedChars -= key.length;
  counted.set(key, tokens);
  countedChars += key.length;
  for (const oldest of counted.keys()) {
    if (counted.size <= MAX_COUNTED && countedChars <= MAX_COUNTED_CHARS) break;
    counted.delete(oldest);
    countedChars -= oldest.length;
  }
}

/** The engine's count of one text; null when it refuses or answers without tokens. Not logged: a long
 * chat counted for the first time is hundreds of requests. */
async function tokenize(model: string, content: string, signal: AbortSignal): Promise<number | null> {
  const response = await fetch(TOKENIZE_ENDPOINT, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ model, content }),
    signal,
  });
  if (!response.ok) return null;
  const tokens = ((await response.json()) as { tokens?: unknown }).tokens;
  return Array.isArray(tokens) ? tokens.length : null;
}

/** The engine's token count of each text, or null when it cannot give them all. Never waits on an
 * engine that is not running this model. */
export async function countTokens(model: string, texts: string[], signal?: AbortSignal): Promise<number[] | null> {
  if (isRemote(model) || signal?.aborted) return null;
  const key = (text: string) => `${model}\u0000${text}`;
  const found = new Map<string, number>([["", 0]]);
  const missing: string[] = [];
  for (const text of new Set(texts)) {
    const known = counted.get(key(text));
    if (known !== undefined) {
      found.set(text, known);
      remember(key(text), known);
    } else if (text) missing.push(text);
  }
  if (missing.reduce((sum, text) => sum + text.length, 0) > MAX_TOKENIZE_CHARS) return null;

  if (missing.length > 0) {
    if ((await isLoadedAt(model, 0)) !== true || signal?.aborted) return null;
    const controller = new AbortController();
    const stop = () => controller.abort();
    const timer = setTimeout(stop, TOKENIZE_TIMEOUT_MS);
    signal?.addEventListener("abort", stop);
    const queue = [...missing];
    let refused = false;
    const worker = async () => {
      for (let text = queue.shift(); text !== undefined && !refused; text = queue.shift()) {
        const tokens = await tokenize(model, text, controller.signal);
        if (tokens === null) refused = true;
        else {
          found.set(text, tokens);
          remember(key(text), tokens);
        }
      }
    };
    try {
      await Promise.all(Array.from({ length: Math.min(TOKENIZE_PARALLEL, missing.length) }, worker));
      if (refused) return null;
    } catch (error) {
      controller.abort();
      logSwallow("agent.tokens", error, "the engine did not count, the ratio is used");
      return null;
    } finally {
      clearTimeout(timer);
      signal?.removeEventListener("abort", stop);
    }
  }

  return texts.map((text) => found.get(text) as number);
}

/** Characters per token of these texts: counted by the engine when it can, else `model`'s learned ratio. One long run
 * of a repeated character can pack far tighter than real text, so the count is capped at four, which only overcounts.
 * It has no floor: Chinese, Japanese, Thai and emoji really take more than a token per character or two. */
export async function charsPerTokenOf(model: string, texts: string[], signal?: AbortSignal): Promise<number> {
  const counts = await countTokens(model, texts, signal);
  const tokens = counts?.reduce((sum, count) => sum + count, 0) ?? 0;
  const chars = texts.reduce((sum, text) => sum + text.length, 0);
  return tokens > 0 && chars > 0 ? Math.min(4, chars / tokens) : ratioFor(model);
}

import { beginLlamaWork } from "../llama";
import { ggufModelName } from "../ai/engineAdapter";
import { engineFailure, engineUnreachable } from "../ai/engineErrors";
import { failureOf, readFailure, sseToLlamaChunks } from "../ai/llamaStream";
import { VOICE_SEARCH_MARKER } from "../prompts";
import { VOICE_FIRST_WORD_MS, VOICE_MAX_CHARS, VOICE_MAX_TOKENS, VOICE_TEMPERATURE } from "./constants";
import { chatEndpoint, isRemote } from "../ai/providers";
import { loggedFetch, logRendererEvent, swallowed } from "../logger";

/** Turns a question into words to say, handing text on the instant it can. Only the first seven
 * characters wait, in case they become a "SEARCH:" marker. */

export interface VoiceTurn {
  role: "user" | "assistant";
  content: string;
}

const MARKER_PROBE = "SEARCH:";

/** Everything that is not a letter or a colon, so "SEARCH :" still matches. */
function probe(head: string): string {
  return head.replace(/\s+/g, "").toUpperCase();
}

/** Whether the reply could still be a search request. True holds the text back; false sends every
 * character straight to the synthesiser. */
export function markerPending(head: string): boolean {
  const seen = probe(head);
  if (seen.length === 0) return true;
  if (seen.length >= MARKER_PROBE.length) return false;
  return MARKER_PROBE.startsWith(seen);
}

export function isMarker(head: string): boolean {
  return probe(head).startsWith(MARKER_PROBE);
}

/** The keywords out of a "SEARCH: ..." line, or null if it is not one. */
export function searchQuery(line: string): string | null {
  const match = line.split("\n")[0].match(VOICE_SEARCH_MARKER);
  const query = match?.[1]?.trim();
  return query ? query : null;
}

/** The part of a marker line after the colon, however it was spaced. */
function queryTail(head: string): string {
  const colon = head.indexOf(":");
  return colon === -1 ? "" : head.slice(colon + 1);
}

const THINK_OPEN = "<think>";
const THINK_CLOSE = "</think>";

/** Drops private reasoning out of speech. A template that writes `<think>` into the reply would
 * otherwise have every word of it read out loud. */
export function createThinkFilter(): (delta: string) => string {
  let buffer = "";
  let thinking = false;

  /** How much of the tail could be the beginning of `tag`. */
  const partial = (text: string, tag: string): number => {
    const most = Math.min(text.length, tag.length - 1);
    for (let length = most; length > 0; length--) {
      if (tag.startsWith(text.slice(text.length - length))) return length;
    }
    return 0;
  };

  return (delta) => {
    buffer += delta;
    let out = "";

    for (;;) {
      if (thinking) {
        const close = buffer.indexOf(THINK_CLOSE);
        if (close === -1) {
          // Keep only what could be part of the closing tag.
          buffer = buffer.slice(buffer.length - partial(buffer, THINK_CLOSE));
          return out;
        }
        buffer = buffer.slice(close + THINK_CLOSE.length);
        thinking = false;
        continue;
      }

      const open = buffer.indexOf(THINK_OPEN);
      if (open === -1) break;

      out += buffer.slice(0, open);
      buffer = buffer.slice(open + THINK_OPEN.length);
      thinking = true;
    }

    const held = partial(buffer, THINK_OPEN);
    out += buffer.slice(0, buffer.length - held);
    buffer = buffer.slice(buffer.length - held);
    return out;
  };
}

export interface StreamOptions {
  model: string;
  messages: { role: string; content: string }[];
  signal?: AbortSignal;
  /** Returning false ends the stream early. */
  onDelta: (delta: string) => boolean | void;
}

/** How a reply ended, for the log: a model can stop without having said a word. */
export interface ReplyEnd {
  /** The provider's finish reason, "timeout" when no word came in time, or "cut" when it was ended here. */
  reason: string;
  /** Everything the model wrote, its reasoning included; 0 when nobody counted. */
  tokens: number;
  reasoningChars: number;
}

export async function streamVoiceChat(options: StreamOptions): Promise<ReplyEnd> {
  const end = beginLlamaWork(options.model);
  try {
    return await streamVoice(options);
  } finally {
    end();
  }
}

async function streamVoice(options: StreamOptions): Promise<ReplyEnd> {
  if (typeof window !== "undefined" && window.draggy?.gguf && !isRemote(options.model)) {
    const started = await window.draggy.gguf.start({ modelPath: ggufModelName(options.model) });
    if (!started?.success && !started?.alreadyRunning) {
      throw new Error(engineFailure(started));
    }
  }

  const end: ReplyEnd = { reason: "cut", tokens: 0, reasoningChars: 0 };
  const controller = new AbortController();
  const stop = () => controller.abort();
  if (options.signal?.aborted) stop();
  options.signal?.addEventListener("abort", stop, { once: true });
  const timer = setTimeout(() => {
    end.reason = "timeout";
    stop();
  }, VOICE_FIRST_WORD_MS);
  try {
    await readVoice(options, controller.signal, end, () => clearTimeout(timer));
  } catch (error) {
    if (end.reason !== "timeout") throw error;
  } finally {
    clearTimeout(timer);
    options.signal?.removeEventListener("abort", stop);
    // A reply that is over early must not go on being written, and paid for, unheard.
    stop();
  }
  return end;
}

async function readVoice(options: StreamOptions, signal: AbortSignal, end: ReplyEnd, onFirstWord: () => void): Promise<void> {
  const response = await loggedFetch(chatEndpoint(options.model), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      model: ggufModelName(options.model),
      stream: true,
      temperature: VOICE_TEMPERATURE,
      max_tokens: VOICE_MAX_TOKENS,
      messages: options.messages,
      chat_template_kwargs: { enable_thinking: false },
      // Some templates ignore that switch. A budget of zero ends the reasoning whatever the template says.
      ...(!isRemote(options.model) ? { cache_prompt: true, thinking_budget_tokens: 0 } : {}),
    }),
    signal,
  });

  if (!response.ok) {
    const body = await response.text().catch(swallowed("renderer.voice", "error body unreadable", ""));
    throw new Error(engineFailure(readFailure(body, response.statusText || `HTTP ${response.status}`)));
  }
  const reader = response.body?.getReader();
  if (!reader) throw new Error(engineUnreachable());

  let written = 0;
  let finish = "stop";
  for await (const chunk of sseToLlamaChunks(reader)) {
    if (chunk.error) throw new Error(engineFailure(failureOf(chunk.error)));
    finish = chunk.done_reason ?? finish;
    end.tokens = chunk.eval_count ?? end.tokens;
    end.reasoningChars += chunk.message?.thinking?.length ?? 0;
    const delta = chunk.message?.content;
    if (!delta) continue;
    onFirstWord();
    if (options.onDelta(delta) === false) return;
    written += delta.length;
    if (written >= VOICE_MAX_CHARS) return;
  }
  end.reason = finish;
}

export interface ReplyRequest {
  model: string;
  system: string;
  /** The conversation so far, oldest first. */
  turns: VoiceTurn[];
  searchEnabled: boolean;
  signal: AbortSignal;
  /** Runs a web search and returns something the model can read. Injected so this module never
   * reaches for the bridge itself. */
  search: (query: string) => Promise<string>;
}

export interface ReplyEvents {
  /** Words the user should hear, as early as they can be said. */
  onSpeech: (piece: string) => void;
  /** The model asked for the web before it would answer. */
  onSearch: (query: string) => void;
}

export interface ReplyResult {
  /** Everything handed to the synthesiser. */
  spoken: string;
  /** The query that was run, if one was. */
  searched: string | null;
  end: ReplyEnd;
}

type Mode = "sniff" | "speak" | "query" | "drop";

/** One spoken answer, with the web round trip if asked. The second pass may not search again: a
 * model handed results will otherwise ask for more of them. */
export async function generateReply(
  request: ReplyRequest,
  events: ReplyEvents,
): Promise<ReplyResult> {
  const messages = [
    { role: "system", content: request.system },
    ...request.turns.map((turn) => ({ role: turn.role, content: turn.content })),
  ];

  let spoken = "";
  let end: ReplyEnd = { reason: "cut", tokens: 0, reasoningChars: 0 };

  const speak = (piece: string) => {
    if (!piece) return;
    spoken += piece;
    events.onSpeech(piece);
  };

  const runPass = async (canSearch: boolean): Promise<string | null> => {
    // Widened deliberately: every later change happens inside the stream
    // callback, which control-flow analysis cannot see.
    let mode = (request.searchEnabled ? "sniff" : "speak") as Mode;
    let head = "";
    let query = "";

    const unthink = createThinkFilter();

    end = await streamVoiceChat({
      model: request.model,
      messages,
      signal: request.signal,
      onDelta: (raw) => {
        const delta = unthink(raw);
        if (!delta) return;
        if (mode === "speak") {
          speak(delta);
          return;
        }

        if (mode === "query" || mode === "drop") {
          const line = delta.indexOf("\n");
          if (mode === "query") query += line === -1 ? delta : delta.slice(0, line);
          if (line === -1) return;

          // The marker line is over: either the query is complete, or the
          // line was swallowed and the answer starts here.
          if (mode === "query") return false;
          mode = "speak";
          speak(delta.slice(line + 1));
          return;
        }

        head += delta;

        if (isMarker(head)) {
          mode = canSearch ? "query" : "drop";
          const tail = queryTail(head);
          const line = tail.indexOf("\n");

          if (mode === "query") {
            query = line === -1 ? tail : tail.slice(0, line);
            if (line !== -1) return false;
            return;
          }

          if (line !== -1) {
            mode = "speak";
            speak(tail.slice(line + 1));
          }
          return;
        }

        if (markerPending(head)) return;

        mode = "speak";
        speak(head);
      },
    });

    // A reply shorter than the marker probe never left the sniffing state, so
    // its few characters are still sitting in the buffer.
    if (mode === "sniff") speak(head);

    return mode === "query" ? query.trim() || null : null;
  };

  const query = await runPass(request.searchEnabled);
  if (!query) return { spoken, searched: null, end };

  events.onSearch(query);
  const findings = await request.search(query);
  if (request.signal.aborted) return { spoken, searched: query, end };

  messages.push({
    role: "user",
    content: findings
      ? `Web results for "${query}":\n${findings}\n\nAnswer out loud from these, in one or two spoken sentences.`
      : `The search for "${query}" found nothing. Say so in a few words, then answer from what you already know.`,
  });

  await runPass(false);
  return { spoken, searched: query, end };
}

/** The handful of results a spoken answer can actually be built from. */
export function summariseResults(
  results: { title: string; snippet: string }[],
  limit = 5,
): string {
  return results
    .slice(0, limit)
    .map((result, index) => `${index + 1}. ${result.title}. ${result.snippet}`)
    .join("\n");
}

/** The web lookup behind a spoken "let me look that up". A failed one reads as no results. */
export async function searchTheWeb(query: string): Promise<string> {
  try {
    const results = (await window.draggy?.searchWeb(query)) ?? [];
    return summariseResults(results);
  } catch (error) {
    logRendererEvent("renderer.voice", "WARN", "web search failed", { error });
    return "";
  }
}

import { beginLlamaWork } from "../llama";
import { ggufModelName } from "../ai/engineAdapter";
import { safeJsonParse } from "../utils";
import type { CompactionState, Message } from "../types";
import { chatEndpoint } from "../ai/providers";
import { loggedFetch, logRendererEvent, logSwallow } from "../logger";
import { FALLBACK_CHARS_PER_TOKEN } from "./contextFit";

/** Folds the older part of a chat into notes, so it never hits the context wall. Appends rather
 * than rewrites, triggers off the model's maximum, and runs after a turn. */

/** Folding starts once the free space falls to this share of the window: room for the next question and reply. */
export const COMPACT_RESERVE_SHARE = 0.25;

/** The free space kept never grows past this, so a huge window fills almost to the top. */
export const COMPACT_RESERVE_MAX = 50_000;

/** Messages kept verbatim at the end, about three turns. Recency is what "it" and "the second one"
 * refer to, and a summary is the wrong shape for that. */
export const KEEP_RECENT_MESSAGES = 6;

/** The smallest fold worth doing. Folding two messages saves nothing and still invalidates the
 * cached prefix. */
export const MIN_FOLD_MESSAGES = 4;

/** How long a summary may run, so folding cannot itself fill the window. */
export const SUMMARY_CHAR_BUDGET = 3000;

/** Per message, in the transcript handed to the summariser. */
const TRANSCRIPT_MESSAGE_LIMIT = 4000;

/** Tokens the summariser may produce. Bounded so a fold cannot run away. */
const SUMMARY_NUM_PREDICT = 1024;


export interface CompactionPlan {
  /** Where this fold starts: the end of whatever was already folded. */
  foldFrom: number;
  /** Exclusive. Messages below this index are represented by the summary. */
  foldThrough: number;
}

export interface PlanOptions {
  existing?: CompactionState | null;
  /** Characters the conversation may occupy before folding is worth it. */
  budgetChars: number;
  keepRecent?: number;
  minFold?: number;
}

/** What one message puts on the wire, near enough for a budget, as the pieces the engine can count. */
export function messageTexts(message: Message): string[] {
  const texts = [message.content || ""];

  for (const attachment of message.attachments || []) {
    texts.push(attachment.name, attachment.content || "");
  }

  // A reply goes back with its reasoning and a recap of its tool work, which the fold has to count.
  if (message.role === "assistant") {
    let work = "";
    for (const step of message.steps || []) {
      if (step.type === "thinking") texts.push(step.content || "");
      else if (work.length < WORK_RECAP_CHARS) work += step.content || "";
    }
    texts.push(work.slice(0, WORK_RECAP_CHARS), ...(message.toolResults || []));
  }

  return texts;
}

/** What one message costs on the wire, near enough for a budget. */
export function messageChars(message: Message): number {
  return messageTexts(message).reduce((total, text) => total + text.length, 0);
}

/** The most a reply's work recap adds on the wire, as agentLoop's HISTORY_WORK_BUDGET. */
const WORK_RECAP_CHARS = 800;

/** Tokens of conversation a fold puts into the notes, near enough to show. */
export function foldedTokens(
  messages: Message[],
  plan: CompactionPlan,
  charsPerToken = FALLBACK_CHARS_PER_TOKEN,
): number {
  let chars = 0;

  for (let index = plan.foldFrom; index < plan.foldThrough; index++) {
    const message = messages[index];
    if (message) chars += messageChars(message);
  }

  return Math.ceil(chars / charsPerToken);
}

/** The fold the user asked for. Everything but the last exchange goes into the notes, however far
 * under the limit the conversation is. */
export function planManualCompaction(
  messages: Message[],
  existing?: CompactionState | null,
): CompactionPlan | null {
  return planCompaction(messages, {
    existing,
    budgetChars: 1,
    keepRecent: 2,
    minFold: 2,
  });
}

/** The texts the whole conversation sends, counting a summary already in place. */
export function conversationTexts(
  messages: Message[],
  existing?: CompactionState | null,
): string[] {
  const texts = existing ? [existing.summary] : [];
  for (const message of messages.slice(existing?.throughIndex ?? 0)) texts.push(...messageTexts(message));
  return texts;
}

/** What the whole conversation costs, counting a summary already in place. */
export function conversationChars(
  messages: Message[],
  existing?: CompactionState | null,
): number {
  return conversationTexts(messages, existing).reduce((total, text) => total + text.length, 0);
}

/** Decides whether to fold, and where. Null when it still fits, when there is too little new
 * material, or when there is no clean boundary. */
export function planCompaction(
  messages: Message[],
  options: PlanOptions,
): CompactionPlan | null {
  const {
    existing = null,
    budgetChars,
    keepRecent = KEEP_RECENT_MESSAGES,
    minFold = MIN_FOLD_MESSAGES,
  } = options;

  if (budgetChars <= 0) return null;

  const foldFrom = existing?.throughIndex ?? 0;
  if (foldFrom > messages.length) return null;

  if (conversationChars(messages, existing) <= budgetChars) return null;

  // Never touch the tail, however far over budget the conversation is.
  const ceiling = messages.length - keepRecent;
  if (ceiling - foldFrom < minFold) return null;

  // Fold up to a user message, so what remains starts with someone asking
  // something rather than half of an exchange.
  let foldThrough = -1;
  for (let index = ceiling; index > foldFrom; index--) {
    if (messages[index]?.role === "user") {
      foldThrough = index;
      break;
    }
  }

  if (foldThrough < 0 || foldThrough - foldFrom < minFold) return null;

  return { foldFrom, foldThrough };
}

/** The messages of a fold, for the summariser. Attachments are named but not included: 50 KB of
 * spreadsheet would consume the whole summary. */
export function renderTranscript(messages: Message[]): string {
  return messages
    .filter((message) => message.notice !== "skill_draft")
    .map((message) => {
      const who = message.role === "user" ? "User" : "Assistant";
      const body = (message.content || "").slice(0, TRANSCRIPT_MESSAGE_LIMIT).trim();

      const files = (message.attachments || [])
        .map((attachment) => attachment.name)
        .join(", ");

      const noted = files ? `\n[attached: ${files}]` : "";
      return `${who}: ${body || "(no text)"}${noted}`;
    })
    .join("\n\n");
}

const SUMMARY_SYSTEM = `You compress a conversation so it can be carried forward in a smaller space. You are not talking to anyone: you are writing notes that another assistant will rely on as its only record of what came before.

Write facts, not narration. "The user is working on a project and asked several questions" is worthless. "Budget is 4200 GBP; deadline 14 March; user rejected Postgres and chose SQLite" is what this is for.

Keep, in this order of priority: decisions reached and the reasons for them; names, numbers, dates, versions, paths, identifiers and exact quotes that matter; what the user is trying to achieve; anything the user asked for that has not been delivered yet; corrections the user made.

Drop: pleasantries, restatements, your own reasoning, anything already superseded by a later message.

Write plain prose or short dashed lines. No headings, no preamble, no closing remark. Do not address the user. Do not say "the conversation" or "in summary". Start with the first fact.`;

/** Extends a summary rather than rewriting it. A rewrite changes the front of the wire, throwing
 * away the cached prefix on every fold. */
export function buildSummaryMessages(
  previous: string | null,
  slice: Message[],
): { role: "system" | "user"; content: string }[] {
  const transcript = renderTranscript(slice);

  const instruction = previous
    ? `Here are notes already written about the earlier part of this conversation:

${previous}

Below is what happened next. Write ONLY the notes for this new part. Do not repeat, rewrite or refer back to the notes above. What you write will be appended to them.

${transcript}`
    : `Write the notes for this conversation.

${transcript}`;

  return [
    { role: "system", content: SUMMARY_SYSTEM },
    { role: "user", content: instruction },
  ];
}

/** How the summary appears on the wire, framed as a record: a bare block of facts in the user role
 * gets answered rather than absorbed. */
export function renderCompactionBlock(state: CompactionState): string {
  return `[Record of the earlier part of this conversation, condensed to save space. These are established facts, not a new question. Continue from the messages that follow.]

${state.summary}

[End of record. The conversation continues below, in full.]`;
}

/** Joins a new section onto an existing summary without disturbing it. */
export function appendSummary(previous: string | null, addition: string): string {
  const next = addition.trim();
  if (!previous) return next;
  if (!next) return previous;
  return `${previous}\n\n${next}`;
}

/** Trims an oversized summary, oldest first. The one operation that disturbs the prefix, and only
 * when the notes themselves have become the problem. */
export function trimSummary(summary: string, budget = SUMMARY_CHAR_BUDGET): string {
  if (summary.length <= budget) return summary;

  const sections = summary.split("\n\n");
  while (sections.length > 1 && sections.join("\n\n").length > budget) {
    sections.shift();
  }

  return sections.join("\n\n").slice(-budget);
}

export interface CompactionRequest {
  model: string;
  /** The summary model's window, which each request must fit; null when its provider does not say. */
  windowTokens: number | null;
  messages: Message[];
  plan: CompactionPlan;
  existing?: CompactionState | null;
  signal?: AbortSignal;
}

/** Transcript characters one summary request can carry. Counted at two characters a token, as code and
 * Cyrillic run, with the instructions, the notes so far and the reply taken out. */
export function summaryRoomChars(windowTokens: number | null, previous: string | null): number {
  if (windowTokens === null) return Infinity;
  return (windowTokens - SUMMARY_NUM_PREDICT) * 2 - SUMMARY_SYSTEM.length - (previous?.length ?? 0);
}

/** The longest run from the start of `plan` whose transcript fits `roomChars`, never less than one message. */
export function firstChunk(messages: Message[], plan: CompactionPlan, roomChars: number): CompactionPlan {
  let chars = 0;
  for (let index = plan.foldFrom; index < plan.foldThrough; index++) {
    chars += renderTranscript([messages[index]]).length + 2;
    if (chars > roomChars && index > plan.foldFrom) return { foldFrom: plan.foldFrom, foldThrough: index };
  }
  return plan;
}

/** How many times a refused piece is retried at half its size. */
const PIECE_HALVINGS = 4;

/** Runs the fold, the only impure thing here. A summariser too small for the whole fold reads it in turns,
 * and the turns that succeeded are kept when a later one fails. */
export async function runCompaction(
  request: CompactionRequest,
): Promise<CompactionState | null> {
  const end = beginLlamaWork(request.model);
  try {
    let state = request.existing ?? null;
    let progressed = false;
    let from = request.plan.foldFrom;
    let cap = Infinity;
    let halvings = 0;
    while (from < request.plan.foldThrough) {
      const room = Math.min(cap, summaryRoomChars(request.windowTokens, state?.summary ?? null));
      const chunk = firstChunk(request.messages, { foldFrom: from, foldThrough: request.plan.foldThrough }, room);
      let next: CompactionState | null;
      try {
        next = await fold({ ...request, plan: chunk, existing: state });
      } catch (error) {
        if (!progressed || request.signal?.aborted) throw error;
        logSwallow("agent.compaction", error, "summary request threw, the pieces already folded are kept");
        break;
      }
      if (!next) {
        // A window the provider does not state can still refuse the piece, so a smaller one is tried.
        if (chunk.foldThrough - chunk.foldFrom < 2 || halvings >= PIECE_HALVINGS) break;
        cap = renderTranscript(request.messages.slice(chunk.foldFrom, chunk.foldThrough)).length / 2;
        halvings++;
        continue;
      }
      state = next;
      progressed = true;
      from = chunk.foldThrough;
    }
    return progressed ? state : null;
  } finally {
    end();
  }
}

async function fold(request: CompactionRequest): Promise<CompactionState | null> {
  const { model, messages, plan, existing = null, signal } = request;

  const slice = messages.slice(plan.foldFrom, plan.foldThrough);
  if (slice.length === 0) return null;

  const summaryMessages = buildSummaryMessages(existing?.summary ?? null, slice);

  const response = await loggedFetch(chatEndpoint(model), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      model: ggufModelName(model),
      stream: false,
      temperature: 0.2,
      max_tokens: SUMMARY_NUM_PREDICT,
      messages: summaryMessages,
      chat_template_kwargs: { enable_thinking: false },
      think: false,
    }),
    signal,
  });

  if (!response.ok) {
    logRendererEvent("agent.compaction", "WARN", "summary request failed", { status: response.status });
    return null;
  }

  const rawText = await response.text();
  const parsed = safeJsonParse<{
    choices?: [{ message?: { content?: string; reasoning_content?: string } }];
  }>(rawText);
  const choice = parsed?.choices?.[0]?.message;
  const rawWritten = choice?.content?.trim() || choice?.reasoning_content?.trim() || "";
  const written = rawWritten
    .replace(/<think>[\s\S]*?<\/think>/gi, "")
    .replace(/<think>[\s\S]*$/gi, "")
    .replace(/<\/think>/gi, "")
    .trim();

  // A model that returns nothing has not compacted anything, and recording an
  // empty summary would throw the folded messages away for good.
  if (!written) return null;

  const summary = trimSummary(appendSummary(existing?.summary ?? null, written));

  return {
    throughIndex: plan.foldThrough,
    summary,
    updatedAt: Date.now(),
  };
}

/** Whether a summary still describes this conversation. Editing inside the folded range rewrites
 * what it claims, so it goes and is rebuilt when idle. */
export function compactionSurvives(
  state: CompactionState | null | undefined,
  messages: Message[],
  editedIndex?: number,
): CompactionState | null {
  if (!state) return null;
  if (state.throughIndex > messages.length) return null;
  if (typeof editedIndex === "number" && editedIndex < state.throughIndex) return null;
  return state;
}

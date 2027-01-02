import { beginLlamaWork } from "../llama";
import { ggufModelName } from "../ai/engineAdapter";
import { isBinary, safeJsonParse } from "../utils";
import type { Attachment, CompactionState, Message } from "../types";
import { chatEndpoint, isRemote } from "../ai/providers";
import { stripThought } from "../toolParsing";
import { loggedFetch, logRendererEvent, logSwallow } from "../logger";
import { FALLBACK_CHARS_PER_TOKEN, shrinkText } from "./contextFit";
import { isSound, soundRefOf } from "../chat/soundRef";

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

/** Per message, in the transcript handed to the summariser: its words, its files together, its tool output together. */
const TRANSCRIPT_MESSAGE_LIMIT = 4000;
const TRANSCRIPT_FILES_LIMIT = 3000;
const TRANSCRIPT_RESULTS_LIMIT = 3000;

/** Tokens the summariser may produce. Bounded so a fold cannot run away. */
export const SUMMARY_NUM_PREDICT = 1024;

/** The same for a model that reasons although it was asked not to, so it gets past its thoughts to the notes. */
const SUMMARY_THINKING_PREDICT = 4096;

/** The least transcript a request carries, however small the window. */
const SMALLEST_PIECE_CHARS = 1000;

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

  if (message.startContext) texts.push(message.startContext);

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
  // What a session-start hook said is sent beside the notes, so a fold does not take it out of the count.
  for (const message of messages.slice(0, existing?.throughIndex ?? 0)) texts.push(message.startContext ?? "");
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

/** The words of an attachment the summariser can read: a file's text or what was said in a sound. A picture, a video and bytes have none. */
function wordsOf(file: Attachment): string {
  if (isSound(file)) return soundRefOf(file)?.words ?? "";
  if (/^(image|video)\//.test(file.type) || !file.content || file.content.startsWith("data:") || isBinary(file.content)) return "";
  return file.content.trim();
}

/** One message for the summariser, at most about `roomChars` long. Files and tool output come as excerpts, since the
 * notes replace them and nothing else would remember what was in them. */
function renderMessage(message: Message, roomChars: number): string {
  const who = message.role === "user" ? "User" : "Assistant";
  const body = shrinkText((message.content || "").trim(), TRANSCRIPT_MESSAGE_LIMIT);
  const files = message.attachments || [];
  const texts = files.map((file) => ({ name: file.name, words: wordsOf(file) })).filter(({ words }) => words);
  const results = (message.toolResults || []).filter((result) => result.trim());

  const parts = [`${who}: ${body || "(no text)"}`];
  if (files.length > 0) parts.push(`[attached: ${files.map((file) => file.name).join(", ")}]`);
  for (const { name, words } of texts) {
    parts.push(`[from ${name}]\n${shrinkText(words, Math.floor(TRANSCRIPT_FILES_LIMIT / texts.length))}`);
  }
  for (const result of results) {
    parts.push(`[tool output]\n${shrinkText(result.trim(), Math.floor(TRANSCRIPT_RESULTS_LIMIT / results.length))}`);
  }
  return shrinkText(parts.join("\n"), roomChars);
}

/** The messages of a fold, for the summariser, none longer than about `roomChars`. */
export function renderTranscript(messages: Message[], roomChars = Infinity): string {
  return messages
    .filter((message) => message.notice !== "skill_draft")
    .map((message) => renderMessage(message, roomChars))
    .join("\n\n");
}

const SUMMARY_SYSTEM = `You compress a conversation so it can be carried forward in a smaller space. You are not talking to anyone: you are writing notes that another assistant will rely on as its only record of what came before.

Write facts, not narration. That something was discussed or asked is worthless.

Keep, in this order of priority: decisions reached and the reasons for them; names, numbers, dates, versions, paths, identifiers and exact quotes that matter; what the user is trying to achieve; anything the user asked for that has not been delivered yet; corrections the user made.

Drop: pleasantries, restatements, your own reasoning, anything already superseded by a later message.

Write plain prose or short dashed lines. No headings, no preamble, no closing remark. Do not address the user. Do not say "the conversation" or "in summary". Start with the first fact.`;

export interface SummaryMessage {
  role: "system" | "user";
  content: string;
}

/** Extends a summary rather than rewriting it. A rewrite changes the front of the wire, throwing
 * away the cached prefix on every fold. */
export function buildSummaryMessages(
  previous: string | null,
  slice: Message[],
  roomChars = Infinity,
): SummaryMessage[] {
  const transcript = renderTranscript(slice, roomChars);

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

/** Newest notes kept word for word when the older ones are summarised again. */
const RECENT_NOTES_CHARS = 1000;

/** What the older notes are asked to fit in, which leaves room for a few more folds. */
const CONDENSED_NOTES_CHARS = 1200;

/** Splits notes that grew too long into the older ones, to be summarised again, and the newest, kept as they are. */
export function splitNotes(summary: string): { older: string; recent: string } {
  const sections = summary.split("\n\n");
  let from = sections.length;
  while (from > 1 && sections.slice(from - 1).join("\n\n").length <= RECENT_NOTES_CHARS) from--;
  return { older: sections.slice(0, from).join("\n\n"), recent: sections.slice(from).join("\n\n") };
}

/** Asks for the older notes again in less space. This changes the front of the wire, so it waits until the notes
 * themselves have become the problem. */
export function buildCondenseMessages(older: string, roomChars = Infinity): SummaryMessage[] {
  return [
    { role: "system", content: SUMMARY_SYSTEM },
    {
      role: "user",
      content: `These are your notes so far. They have grown too long. Write them again in at most ${CONDENSED_NOTES_CHARS} characters. Merge what repeats, shorten what can be said in fewer words, and leave out only what a later note replaced. Keep every decision, name, number, path and open request that still matters.

${shrinkText(older, roomChars)}`,
    },
  ];
}

/** Heads notes that lost their oldest part, so the model does not take them for the whole record. */
const NOTES_LEFT_OUT = "[The oldest notes no longer fit and were left out.]";

/** The last resort for notes that could not be summarised again: drops the oldest and says so. */
export function trimSummary(summary: string, budget: number): string {
  if (summary.length <= budget) return summary;

  const room = Math.max(1, budget - NOTES_LEFT_OUT.length - 2);
  const sections = summary.split("\n\n").filter((section) => section !== NOTES_LEFT_OUT);
  while (sections.length > 1 && sections.join("\n\n").length > room) {
    sections.shift();
  }

  return `${NOTES_LEFT_OUT}\n\n${sections.join("\n\n").slice(-room)}`;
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

/** Tokens a summary request asks for. A model that thinks first gets more, but never over half its window. */
function summaryTokens(windowTokens: number | null, thinks: boolean): number {
  if (!thinks) return SUMMARY_NUM_PREDICT;
  return Math.max(SUMMARY_NUM_PREDICT, Math.min(SUMMARY_THINKING_PREDICT, Math.floor((windowTokens ?? Infinity) / 2)));
}

/** Transcript characters one summary request can carry. Counted at two characters a token, as code and
 * Cyrillic run, with the instructions, the notes so far and the reply taken out. */
export function summaryRoomChars(windowTokens: number | null, previous: string | null, replyTokens = SUMMARY_NUM_PREDICT): number {
  if (windowTokens === null) return Infinity;
  const room = (windowTokens - replyTokens) * 2 - SUMMARY_SYSTEM.length - (previous?.length ?? 0);
  return Math.max(SMALLEST_PIECE_CHARS, room);
}

/** The longest the notes may get when they cannot be summarised again: the next fold still has to fit beside them. */
function notesLimit(windowTokens: number | null): number {
  const room = summaryRoomChars(windowTokens, null) - TRANSCRIPT_MESSAGE_LIMIT;
  return Math.min(2 * SUMMARY_CHAR_BUDGET, Math.max(SUMMARY_CHAR_BUDGET, room));
}

/** The longest run from the start of `plan` whose transcript fits `roomChars`, never less than one message. */
export function firstChunk(messages: Message[], plan: CompactionPlan, roomChars: number): CompactionPlan {
  let chars = 0;
  for (let index = plan.foldFrom; index < plan.foldThrough; index++) {
    chars += renderTranscript([messages[index]], roomChars).length + 2;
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
    let thinks = false;
    while (from < request.plan.foldThrough) {
      const replyTokens = summaryTokens(request.windowTokens, thinks);
      const room = Math.min(cap, summaryRoomChars(request.windowTokens, state?.summary ?? null, replyTokens));
      const chunk = firstChunk(request.messages, { foldFrom: from, foldThrough: request.plan.foldThrough }, room);
      const slice = request.messages.slice(chunk.foldFrom, chunk.foldThrough);
      let reply: SummaryReply;
      try {
        reply = await askForNotes(request, buildSummaryMessages(state?.summary ?? null, slice, room), replyTokens);
      } catch (error) {
        if (!progressed || request.signal?.aborted) throw error;
        logSwallow("agent.compaction", error, "summary request threw, the pieces already folded are kept");
        break;
      }
      if ("refused" in reply) {
        if (reply.refused === "onlyThoughts") {
          if (thinks) break;
          thinks = true;
          continue;
        }
        // A window the provider does not state can still refuse the piece, so a smaller one is tried.
        const size = renderTranscript(slice, room).length;
        if (size <= SMALLEST_PIECE_CHARS || halvings >= PIECE_HALVINGS) break;
        cap = Math.floor(size / 2);
        halvings++;
        continue;
      }
      const summary = await keepShort(request, appendSummary(state?.summary ?? null, reply.notes), replyTokens);
      state = { throughIndex: chunk.foldThrough, summary, updatedAt: Date.now() };
      progressed = true;
      from = chunk.foldThrough;
    }
    return progressed ? state : null;
  } finally {
    end();
  }
}

/** Notes over their budget have their older part summarised again. When that fails they stay as they are for the next
 * fold to try, up to the limit where the oldest have to go. */
async function keepShort(request: CompactionRequest, summary: string, replyTokens: number): Promise<string> {
  if (summary.length <= SUMMARY_CHAR_BUDGET) return summary;
  const limit = notesLimit(request.windowTokens);
  const { older, recent } = splitNotes(summary);
  try {
    const messages = buildCondenseMessages(older, summaryRoomChars(request.windowTokens, null, replyTokens));
    const reply = await askForNotes(request, messages, replyTokens);
    if ("notes" in reply && reply.notes.length < older.length) return trimSummary(appendSummary(reply.notes, recent), limit);
  } catch (error) {
    if (request.signal?.aborted) throw error;
    logSwallow("agent.compaction", error, "long notes could not be summarised again, kept as they are");
  }
  return trimSummary(summary, limit);
}

/** What a summary request brought: notes, or why there are none. */
export type SummaryReply = { notes: string } | { refused: "failed" | "onlyThoughts" };

/** Reads the notes out of a reply. Reasoning is never taken for them: it is about writing notes, not the notes. */
export function readSummaryReply(ok: boolean, body: string): SummaryReply {
  if (!ok) return { refused: "failed" };
  const message = safeJsonParse<{
    choices?: [{ message?: { content?: string; reasoning?: string; reasoning_content?: string } }];
  }>(body)?.choices?.[0]?.message;
  const content = message?.content?.trim() ?? "";
  const thoughtApart = Boolean((message?.reasoning_content || message?.reasoning)?.trim());
  const notes = thoughtApart ? content : stripThought(content).trim();
  if (notes) return { notes };
  return { refused: content || thoughtApart ? "onlyThoughts" : "failed" };
}

async function askForNotes(request: CompactionRequest, messages: SummaryMessage[], replyTokens: number): Promise<SummaryReply> {
  const response = await loggedFetch(chatEndpoint(request.model), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      model: ggufModelName(request.model),
      stream: false,
      max_tokens: replyTokens,
      messages,
      // Some providers' models refuse any temperature but their own.
      ...(isRemote(request.model) ? {} : { temperature: 0.2, thinking_budget_tokens: 0 }),
      chat_template_kwargs: { enable_thinking: false },
      think: false,
    }),
    signal: request.signal,
  });

  const reply = readSummaryReply(response.ok, response.ok ? await response.text() : "");
  if ("refused" in reply) {
    logRendererEvent("agent.compaction", "WARN", "summary request brought no notes", { status: response.status, reason: reply.refused });
  }
  return reply;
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

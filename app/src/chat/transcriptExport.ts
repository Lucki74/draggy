import type { Attachment, ChatSession, Message, MessageVersion, SearchStep, TurnMetrics } from "../types";
import type { PlanItem } from "../plan/plan";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import geologicaFont from "@fontsource-variable/geologica/files/geologica-latin-wght-normal.woff2?inline";
import monoFont from "@fontsource-variable/jetbrains-mono/files/jetbrains-mono-latin-wght-normal.woff2?inline";
import { escapeHtml, localDay } from "../utils";
import { shownMessage } from "../agent/turnHistory";
import { dataUrlOf, trackImages } from "../images/imageTracker";
import { replaceInProse, withPicturesNamed } from "./AnswerImage";
import { withSourceLinks } from "./citationContext";
import { rehypeLongWords } from "./longWords";
import { RAIL, rehypePaperTables } from "./paperTables";
import { exportFilename } from "./export";

/** The whole conversation as a file: every message, thinking, each tool step with its inputs and
 * outputs, edits as before/after, the plan and the metrics. One view feeds both formats, so they
 * cannot disagree about what was in the chat. */

export interface TranscriptOptions {
  now?: Date;
  /** Leave out tool calls and their output. On by default. */
  steps?: boolean;
  /** Leave out the model's thinking. On by default. */
  thinking?: boolean;
}

export type ExportFormat = "md" | "html" | "pdf";

type Field = [string, string];

type Block =
  | { kind: "prose"; title: string; text: string }
  | { kind: "code"; title: string; text: string; lang: string }
  | { kind: "diff"; title: string; before: string; after: string }
  | { kind: "fields"; title: string; rows: Field[] }
  | { kind: "list"; title: string; items: string[] };

interface StepView {
  label: string;
  summary: string;
  /** The model's raw notes, which may hold HTML or Markdown that is not meant as such. */
  thought?: boolean;
  blocks: Block[];
  failed: boolean;
  tookMs?: number;
}

interface Body {
  text: string;
  thinking: string;
  notes: string[];
  attachments: string[];
  pictures: { name: string; source: string }[];
  steps: StepView[];
  metrics: Field[];
  responseTokens?: number;
  totalMs?: number;
}

interface MessageView extends Body {
  heading: string;
  role: Message["role"];
  alternates: { label: string; body: Body }[];
  tail: MessageView[];
}

interface TranscriptView {
  title: string;
  date: string;
  plan: PlanItem[];
  messages: MessageView[];
  condensed: boolean;
  stats: TranscriptStats;
}

interface TranscriptStats {
  turns: number;
  tools: number;
  totalMs: number;
  tokens: number;
}

/** The shape both a message and one of its versions share, which is what gets shown. */
interface Shown {
  content: string;
  textContent?: string;
  thinkingContent?: string | null;
  steps?: SearchStep[];
  metrics?: TurnMetrics | null;
  attachments?: Attachment[];
  failed?: boolean;
  error?: string;
  stopped?: boolean;
  interrupted?: boolean;
  tail?: Message[];
}

function oneLine(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

function humanize(type: string): string {
  return type.replace(/_/g, " ");
}

function metricsRows(metrics: TurnMetrics): Field[] {
  const rows: Field[] = [
    ["Model", metrics.model],
    ["Prompt tokens", String(metrics.promptTokens)],
    ["Response tokens", String(metrics.responseTokens)],
    ["Tokens per second", metrics.tokensPerSecond > 0 ? metrics.tokensPerSecond.toFixed(1) : "n/a"],
    ["Time to first token", metrics.timeToFirstTokenMs === null ? "n/a" : `${Math.round(metrics.timeToFirstTokenMs)} ms`],
    ["Prompt time", `${Math.round(metrics.promptMs)} ms`],
    ["Response time", `${Math.round(metrics.responseMs)} ms`],
    ["Load time", `${Math.round(metrics.loadMs)} ms`],
    ["Total time", `${Math.round(metrics.totalMs)} ms`],
    ["Context window", String(metrics.contextWindow)],
    ["GPU", metrics.gpuPercent === null ? "n/a" : `${metrics.gpuPercent}%`],
  ];
  if (metrics.breakdown) {
    const parts = Object.entries(metrics.breakdown)
      .filter(([, tokens]) => typeof tokens === "number" && tokens > 0)
      .map(([part, tokens]) => `${part} ${tokens}`);
    if (parts.length > 0) rows.push(["Context breakdown", parts.join(", ")]);
  }
  return rows;
}

const thoughtBlock = (text: string): Block => ({ kind: "code", title: "Thinking", text, lang: "text" });

function stepView(step: SearchStep, prose: (text: string) => string): StepView {
  const rows: Field[] = [];
  const blocks: Block[] = [];

  if (step.approval) {
    rows.push(["Tool", step.approval.tool]);
    if (step.approval.target) rows.push(["Target", step.approval.target]);
    rows.push(["Reason", step.approval.reason]);
    if (step.answer) rows.push(["Answer", step.answer]);
  }
  if (step.url) rows.push(["URL", step.url]);
  if (step.filepath) rows.push(["File", step.filepath]);
  if (step.filename) rows.push(["File name", step.filename]);
  if (step.language) rows.push(["Language", step.language]);
  if (step.model) rows.push(["Model", step.model]);
  if (step.retry) rows.push(["Retry", `${step.retry.attempt} of ${step.retry.of}`]);
  if (step.thoughtTime !== undefined) rows.push(["Thought time", `${step.thoughtTime.toFixed(1)} s`]);
  if (step.skill) rows.push(["Skill", step.skill]);
  if (step.checkpointId !== undefined) rows.push(["Checkpoint", String(step.checkpointId)]);
  if (step.change) rows.push(["Change", step.change]);
  if (step.reason) rows.push(["Error", step.reason]);
  if (step.adminReason) rows.push(["Reason given by the model", step.adminReason]);
  if (step.image) {
    const image = step.image;
    rows.push(["Prompt", image.prompt], ["Status", image.status]);
    if (image.model) rows.push(["Model", image.model]);
    if (image.seed !== undefined) rows.push(["Seed", String(image.seed)]);
    if (image.width && image.height) rows.push(["Size", `${image.width} x ${image.height}`]);
    if (image.path) rows.push(["File", image.path]);
    if (image.error) rows.push(["Error", image.error]);
  }
  if (rows.length > 0) blocks.push({ kind: "fields", title: "Details", rows });

  if (step.cut) blocks.push({ kind: "prose", title: "Note", text: "Cut off mid-file, so nothing was saved." });
  if (step.question) {
    blocks.push({ kind: "prose", title: "Question", text: step.question.text });
    if (step.question.options.length > 0) {
      blocks.push({ kind: "list", title: "Options", items: step.question.options });
    }
  }
  if (step.reply === "cancelled") {
    blocks.push({ kind: "prose", title: "Reply", text: "Cancelled." });
  } else if (step.reply) {
    const reply: Field[] = [["Choices", step.reply.choices.join(", ") || "none"]];
    if (step.reply.text) reply.push(["Text", step.reply.text]);
    blocks.push({ kind: "fields", title: "Reply", rows: reply });
  }

  if (step.fileContent !== undefined) {
    blocks.push({ kind: "code", title: "File content", text: step.fileContent, lang: step.language ?? "" });
  }
  if (step.before !== undefined || step.after !== undefined) {
    blocks.push({ kind: "diff", title: "Edit", before: step.before ?? "", after: step.after ?? "" });
  }
  if (step.stdout) blocks.push({ kind: "code", title: "stdout", text: step.stdout, lang: "text" });
  if (step.stderr) blocks.push({ kind: "code", title: "stderr", text: step.stderr, lang: "text" });
  if (step.results && step.results.length > 0) {
    const items = step.results.map((result) => `${result.title} <${result.url}>: ${oneLine(result.snippet)}`);
    blocks.push({ kind: "list", title: "Results", items });
  }
  if (step.libraryHits && step.libraryHits.length > 0) {
    const items = step.libraryHits.map((hit) => `${hit.name} (${hit.score}) ${hit.path}`);
    blocks.push({ kind: "list", title: "Library", items });
  }
  if (step.app?.html) blocks.push({ kind: "code", title: "Widget HTML", text: step.app.html, lang: "html" });

  const thought = step.type === "thinking";
  if (thought && step.content) blocks.unshift(thoughtBlock(step.content));
  return {
    label: humanize(step.type),
    summary: oneLine(step.type === "text" ? prose(step.content ?? "") : (step.content ?? "")),
    thought,
    blocks,
    failed: Boolean(step.failed || step.reason),
    tookMs: step.tookMs,
  };
}

/** What the reader saw of one version, or of the message itself when it has none. */
function bodyOf(message: Message, shown: Shown, options: TranscriptOptions, before: Message[]): Body {
  // A picture's ID counts every picture up to and including this version of the reply.
  const images = () => trackImages([...before, { ...message, steps: shown.steps }]);
  const prose = (written: string) => (message.role === "assistant" ? withPicturesNamed(withSourceLinks(written, shown.steps ?? []), images) : written);
  const attachments = shown.attachments ?? message.attachments;
  const text = prose(shown.textContent ?? shown.content ?? "").trim();
  const thinking = options.thinking === false ? "" : (shown.thinkingContent ?? "").trim();
  const steps = options.steps === false ? [] : (shown.steps ?? [])
    .filter((step) => step.type !== "tool_call" && (options.thinking !== false || step.type !== "thinking"))
    .map((step) => stepView(step, prose));

  const notes: string[] = [];
  if (shown.failed) notes.push(`Failed: ${shown.error ?? "unknown error"}`);
  if (shown.stopped) notes.push("Stopped by the user");
  if (shown.interrupted) notes.push("The app closed while this reply was being written");

  return {
    text,
    thinking,
    notes,
    attachments: (attachments ?? []).map((file) => file.name),
    pictures: (attachments ?? []).flatMap((file) => {
      const source = dataUrlOf(file);
      return source ? [{ name: file.name, source }] : [];
    }),
    steps,
    metrics: shown.metrics ? metricsRows(shown.metrics) : [],
    responseTokens: shown.metrics?.responseTokens,
    totalMs: shown.metrics?.totalMs,
  };
}

function headingOf(message: Message, assistantName: string): string {
  if (message.role === "user") return "You";
  if (message.role === "system") return "System";
  return assistantName;
}

function messageViews(messages: Message[], assistantName: string, options: TranscriptOptions, before: Message[] = []): MessageView[] {
  const history = [...before, ...messages.map(shownMessage)];
  return messages.map((message, position) => messageView(message, assistantName, options, history.slice(0, before.length + position)));
}

/** `before` is the conversation up to this message, as shown. */
function messageView(message: Message, assistantName: string, options: TranscriptOptions, before: Message[]): MessageView {
  const versions: MessageVersion[] | undefined = message.versions;
  const index = message.currentVersionIndex ?? (versions ? versions.length - 1 : 0);
  const shown: Shown = versions && index < versions.length ? versions[index] : message;

  const body = bodyOf(message, shown, options, before);
  if (message.role === "assistant" && !body.text && body.steps.length === 0 && body.notes.length === 0) {
    body.notes.push("No reply");
  }
  if (message.fold) {
    const state = message.fold.status === "running" ? "being folded" : "folded";
    body.notes.unshift(`Earlier conversation ${state} into notes (about ${message.fold.tokens} tokens)`);
  }

  const alternates = (versions ?? [])
    .map((version, position) => ({ version, position }))
    .filter(({ position }) => position !== index)
    .map(({ version, position }) => ({
      label: `Version ${position + 1}`,
      body: bodyOf(message, version, options, before),
    }));

  const tail = messageViews((shown.tail ?? message.tail ?? []).filter(shownInTranscript), assistantName, options, [...before, shownMessage(message)]);

  return {
    heading: headingOf(message, assistantName),
    role: message.role,
    ...body,
    alternates,
    tail,
  };
}

/** The offer to draft a skill is a button in the app, not part of the conversation. */
function shownInTranscript(message: Message): boolean {
  return message.notice !== "skill_draft";
}

function statsOf(messages: MessageView[]): TranscriptStats {
  const stats: TranscriptStats = { turns: 0, tools: 0, totalMs: 0, tokens: 0 };
  for (const message of messages) {
    if (message.role === "user") stats.turns += 1;
    stats.tools += message.steps.length;
    stats.totalMs += message.totalMs ?? 0;
    stats.tokens += message.responseTokens ?? 0;
  }
  return stats;
}

function transcriptView(session: ChatSession, options: TranscriptOptions): TranscriptView {
  const now = options.now ?? new Date();
  const lastAssistant = [...session.messages].reverse().find((message) => message.role === "assistant");
  const assistantName =
    lastAssistant?.metrics?.model || session.generation?.model || "Assistant";

  const messages = messageViews(session.messages.filter(shownInTranscript), assistantName, options);
  return {
    title: oneLine(session.title || "Conversation"),
    date: localDay(now),
    plan: session.plan ?? [],
    messages,
    condensed: Boolean(session.compaction),
    stats: statsOf(messages),
  };
}

/** A fence longer than any backtick run in the text, so the text cannot close it early. */
function fence(text: string, lang: string): string {
  const longest = Math.max(0, ...(text.match(/`+/g) ?? []).map((run) => run.length));
  const marks = "`".repeat(Math.max(3, longest + 1));
  return `${marks}${lang}\n${text.replace(/\s+$/, "")}\n${marks}`;
}

/** A reply stopped inside a code block leaves it open, and an open fence runs to the end of the document. */
function closeFences(text: string): string {
  let open: string | null = null;
  for (const line of text.split(/\r?\n/)) {
    const marks = /^ {0,3}(`{3,}|~{3,})/.exec(line)?.[1];
    if (!marks) continue;
    if (open === null) open = marks;
    else if (marks[0] === open[0] && marks.length >= open.length && line.trim() === marks) open = null;
  }
  return open === null ? text : `${text.replace(/\s+$/, "")}\n${open}`;
}

function diffText(before: string, after: string): string {
  const removed = before ? before.split(/\r?\n/).map((line) => `- ${line}`) : [];
  const added = after ? after.split(/\r?\n/).map((line) => `+ ${line}`) : [];
  return [...removed, ...added].join("\n");
}

function seconds(ms: number): string {
  if (ms < 1000) return `${(ms / 1000).toFixed(1)}s`;
  const whole = Math.round(ms / 1000);
  return whole < 60 ? `${whole}s` : `${Math.floor(whole / 60)}m ${whole % 60}s`;
}

function tokenCount(tokens: number): string {
  return tokens >= 1000 ? `${(tokens / 1000).toFixed(1)}k` : String(tokens);
}

/** One line of figures: turns, tool calls, time and tokens, leaving out what the chat has none of. */
function statParts(stats: TranscriptStats): [string, string][] {
  const parts: [string, string][] = [[String(stats.turns), stats.turns === 1 ? "turn" : "turns"]];
  if (stats.tools > 0) parts.push([String(stats.tools), stats.tools === 1 ? "tool call" : "tool calls"]);
  if (stats.totalMs > 0) parts.push([seconds(stats.totalMs), "working"]);
  if (stats.tokens > 0) parts.push([tokenCount(stats.tokens), "tokens"]);
  return parts;
}

/** What a reply line says after the model's name: tokens out and how long it took. */
function replyFacts(body: Body): string[] {
  const facts: string[] = [];
  if (body.responseTokens) facts.push(`${tokenCount(body.responseTokens)} tokens`);
  if (body.totalMs) facts.push(seconds(body.totalMs));
  return facts;
}

function stepLine(step: StepView): string {
  // A thought stands under its row in a fence, which keeps it plain text.
  return [step.thought ? "" : step.summary, step.tookMs !== undefined ? seconds(step.tookMs) : "", step.failed ? "failed" : ""]
    .filter(Boolean)
    .join(" · ");
}

// ---------- Markdown ----------

function writeBlockMarkdown(lines: string[], block: Block): void {
  if (block.kind === "prose") {
    lines.push(`*${block.title}*`, "", block.text, "");
  } else if (block.kind === "code") {
    lines.push(`*${block.title}*`, "", fence(block.text, block.lang), "");
  } else if (block.kind === "diff") {
    lines.push(`*${block.title}*`, "", fence(diffText(block.before, block.after), "diff"), "");
  } else if (block.kind === "fields") {
    lines.push(`*${block.title}*`, "");
    for (const [key, value] of block.rows) lines.push(`- **${key}:** ${oneLine(value)}`);
    lines.push("");
  } else {
    lines.push(`*${block.title}*`, "");
    for (const item of block.items) lines.push(`- ${oneLine(item)}`);
    lines.push("");
  }
}

/** A folded section: GitHub, Obsidian and most viewers show only the summary until it is opened. */
function writeFold(lines: string[], summary: string, write: () => void): void {
  lines.push("<details>", `<summary>${escapeHtml(summary)}</summary>`, "");
  write();
  lines.push("</details>", "");
}

function writeBodyMarkdown(lines: string[], body: Body): void {
  for (const note of body.notes) lines.push(`*${note}*`, "");
  if (body.attachments.length > 0) lines.push(`*Attached: ${body.attachments.join(", ")}*`, "");

  if (body.thinking) writeFold(lines, "Thinking", () => lines.push(fence(body.thinking, "text"), ""));

  if (body.steps.length > 0) {
    const count = body.steps.length;
    writeFold(lines, `${count} ${count === 1 ? "tool call" : "tool calls"}`, () => {
      body.steps.forEach((step, position) => {
        const line = stepLine(step);
        lines.push(`**${position + 1}. ${step.label}**${line ? ` · ${line}` : ""}`, "");
        for (const block of step.blocks) writeBlockMarkdown(lines, block);
      });
    });
  }

  if (body.text) lines.push(closeFences(body.text), "");

  if (body.metrics.length > 0) {
    writeFold(lines, "Metrics", () => {
      for (const [key, value] of body.metrics) lines.push(`- ${key}: ${value}`);
      lines.push("");
    });
  }
}

function writeMessageMarkdown(lines: string[], message: MessageView): void {
  const facts = message.role === "assistant" ? replyFacts(message) : [];
  lines.push(`**${message.heading}**${facts.length > 0 ? ` · ${facts.join(" · ")}` : ""}`, "");
  writeBodyMarkdown(lines, message);
  for (const alternate of message.alternates) {
    writeFold(lines, alternate.label, () => writeBodyMarkdown(lines, alternate.body));
  }
  if (message.tail.length > 0) {
    writeFold(lines, "Conversation after this version", () => {
      for (const next of message.tail) writeMessageMarkdown(lines, next);
    });
  }
}

/** At most one blank line in a row, except in code, where they stay as written. */
function joinBlocks(lines: string[]): string {
  const blocks = lines.map((line) =>
    replaceInProse(line.replace(/\r\n/g, "\n"), /\n{3,}/g, false, () => "\n\n").replace(/^\n+|\n+$/g, ""),
  );
  return blocks.filter((block, position) => block !== "" || blocks[position - 1] !== "").join("\n");
}

/** A whole conversation as Markdown: each message under its speaker, with thinking, tool calls and
 * metrics folded away under the reply they belong to. */
export function chatToMarkdown(session: ChatSession, options: TranscriptOptions = {}): string {
  const view = transcriptView(session, options);
  const stats = statParts(view.stats).map(([value, label]) => `${value} ${label}`);
  const lines: string[] = [`# ${view.title}`, "", `*${[...stats, `exported from Draggy on ${view.date}`].join(" · ")}*`, ""];

  if (view.plan.length > 0) {
    lines.push("## Plan", "");
    for (const item of view.plan) {
      const mark = item.status === "done" ? "x" : " ";
      lines.push(`- [${mark}] ${oneLine(item.text)}`);
    }
    lines.push("");
  }

  if (view.messages.length === 0) {
    lines.push("This conversation is empty.", "");
  }
  view.messages.forEach((message, position) => {
    if (position > 0 && message.role === "user") lines.push("---", "");
    writeMessageMarkdown(lines, message);
  });

  if (view.condensed) {
    lines.push("---", "", "*Part of this conversation had been condensed into notes for the model.*", "");
  }

  return joinBlocks(lines) + "\n";
}

// ---------- HTML ----------

// An image would load from the web when the file is opened, so it becomes a link to the picture instead.
const MARKDOWN_ELEMENTS = {
  img: ({ src, alt }: { src?: string | Blob; alt?: string }) =>
    createElement("a", { href: typeof src === "string" ? src : undefined }, alt || (typeof src === "string" ? src : "image")),
};

/** Renders Markdown to static HTML. Raw HTML in the text is shown as text and unsafe links are
 * emptied, so a reply cannot put a script or a remote file into the page. */
function markdownHtml(text: string, isInBubble = false): string {
  return renderToStaticMarkup(
    createElement(
      ReactMarkdown,
      {
        remarkPlugins: [remarkGfm],
        rehypePlugins: [rehypeLongWords, [rehypePaperTables, { isInBubble }]],
        components: MARKDOWN_ELEMENTS,
      },
      closeFences(text),
    ),
  );
}

const STYLE = `
@font-face { font-family: "Geologica"; font-weight: 100 900; font-display: swap; src: url("${geologicaFont}") format("woff2"); }
@font-face { font-family: "JetBrains Mono"; font-weight: 100 800; font-display: swap; src: url("${monoFont}") format("woff2"); }
:root {
  color-scheme: light dark;
  --canvas: #f5f7f9; --base: #ffffff; --raised: #eaedf1; --fg: #1a1e24; --fg2: #565b62; --fg3: #666b70; --rule: #dde1e6;
  --code: #f0f2f5; --accent: #d55e00; --accent-ink: #ad4c00; --ok: #2f7d4f; --bad: #bd1f3d;
  --add-bg: #e3f5e8; --add-fg: #14532d; --del-bg: #fbe6e3; --del-fg: #7f1d1d;
}
@media (prefers-color-scheme: dark) {
  :root {
    --canvas: #0e1012; --base: #15171a; --raised: #1f2225; --fg: #e7eaed; --fg2: #a6abb2; --fg3: #858a90; --rule: #2a2e33;
    --code: #0b0d0f; --accent-ink: #d96e1a; --ok: #8fd1a5; --bad: #fa7f8e;
    --add-bg: #17301f; --add-fg: #a7e8b9; --del-bg: #3a1c1c; --del-fg: #f5b5b0;
  }
}
* { box-sizing: border-box; }
body { margin: 0; background: var(--canvas); color: var(--fg); font: 15px/1.6 Geologica, sans-serif; }
code, pre, .mono { font-family: "JetBrains Mono", monospace; font-variant-ligatures: none; }
main { max-width: 860px; margin: 24px auto 64px; background: var(--base); border-radius: 10px; overflow: hidden; }
header { padding: 22px 26px 18px; border-bottom: 1px solid var(--rule); }
h1 { font-size: 1.35em; font-weight: 600; letter-spacing: -0.01em; line-height: 1.3; margin: 0 0 12px; overflow-wrap: anywhere; }
.stats { display: flex; flex-wrap: wrap; gap: 6px 22px; margin: 0; font-size: 12px; color: var(--fg2); }
.stats b { display: block; font-size: 15px; font-weight: 600; color: var(--fg); }
.plan { list-style: none; margin: 16px 0 0; padding: 12px 14px; border: 1px solid var(--rule); border-radius: 8px; font-size: 13px; }
.plan li::before { content: "\\25CB"; color: var(--fg3); margin-inline-end: 8px; }
.plan li.done { color: var(--fg3); text-decoration: line-through; }
.plan li.done::before { content: "\\2713"; color: var(--accent); }
.timeline { padding: 22px 26px 30px; }
.ev { display: grid; grid-template-columns: 52px 18px minmax(0, 1fr); gap: 0 10px; position: relative; }
.ev::before { content: ""; position: absolute; left: 70px; top: 0; bottom: 0; width: 1px; background: var(--rule); }
.ev:last-child::before { bottom: auto; height: 14px; }
.ts { font-size: 11px; color: var(--fg3); text-align: end; padding-top: 3px; font-variant-numeric: tabular-nums; }
.nd { position: relative; z-index: 1; width: 11px; height: 11px; margin: 6px auto 0; border-radius: 50%; background: var(--base); border: 2px solid var(--fg3); }
.ev.user .nd { background: var(--fg); border-color: var(--fg); }
.ev.assistant .nd { background: var(--accent); border-color: var(--accent); }
.ev.tool .nd { width: 7px; height: 7px; margin-top: 8px; }
.ev.tool.failed .nd { border-color: var(--bad); }
.ct { min-width: 0; padding-bottom: 20px; }
.ev.tool .ct { padding-bottom: 6px; font-size: 13px; }
.who { font-size: 12px; font-weight: 600; margin-bottom: 4px; }
.who span { font-weight: 400; color: var(--fg3); margin-inline-start: 6px; }
.bubble { background: var(--canvas); border-radius: 8px; padding: 10px 14px; }
.photo { display: block; max-width: 100%; max-height: 320px; margin: 6px 0 10px; border-radius: 8px; }
.note { color: var(--fg2); font-size: 12.5px; font-style: italic; margin: 4px 0; }
details > summary { cursor: pointer; list-style: none; }
details > summary::-webkit-details-marker { display: none; }
.row { display: flex; align-items: baseline; gap: 8px; color: var(--fg2); min-width: 0; }
.row .tn { flex: none; font-size: 11.5px; color: var(--fg); background: var(--raised); padding: 0 6px; border-radius: 4px; }
.row .sm { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.row .st { flex: none; font-size: 11px; color: var(--ok); }
.failed .row .st { color: var(--bad); }
details.step > summary:hover .sm, details.fold > summary:hover { color: var(--fg); }
details.step[open] .sm { white-space: normal; overflow-wrap: anywhere; }
details.fold { margin: 8px 0 0; font-size: 13px; }
details.fold > summary { color: var(--fg3); }
details.fold > summary::before, details.step > summary .tn::before { content: "\\25B8  "; }
details.fold[open] > summary::before, details.step[open] > summary .tn::before { content: "\\25BE  "; }
.inner { margin: 6px 0 4px; padding-inline-start: 12px; border-inline-start: 2px solid var(--rule); }
.block { margin: 8px 0; }
.block h4 { margin: 0 0 4px; font-size: 11px; font-weight: 500; text-transform: uppercase; letter-spacing: 0.06em; color: var(--fg3); }
.prose { overflow-wrap: anywhere; }
.prose > :first-child { margin-top: 0; }
.prose > :last-child { margin-bottom: 0; }
.prose p, .prose ul, .prose ol, .prose pre, .prose table, .prose blockquote { margin: 0 0 0.75em; }
.prose h1, .prose h2, .prose h3, .prose h4 { font-size: 1.02em; font-weight: 600; margin: 1.1em 0 0.4em; }
.prose h1 { font-size: 1.2em; } .prose h2 { font-size: 1.1em; }
.prose ul, .prose ol { padding-inline-start: 1.4em; }
.prose li { margin: 0.15em 0; }
.prose a { color: var(--accent-ink); }
.prose code { font-size: 0.86em; background: var(--code); padding: 0.1em 0.35em; border-radius: 4px; }
.prose pre code { background: none; padding: 0; font-size: 12.5px; }
.prose table { border-collapse: collapse; font-size: 0.92em; display: block; overflow-x: auto; }
.prose th, .prose td { border-bottom: 1px solid var(--rule); padding: 5px 14px 5px 0; text-align: start; overflow-wrap: break-word; }
.prose .long-word { display: inline-block; min-width: 16ch; overflow-wrap: anywhere; text-decoration: inherit; }
.prose code:has(> .long-word) { display: inline-block; }
.prose th { font-weight: 600; color: var(--fg2); }
@media screen { .prose wbr { display: none; } }
.prose blockquote { padding-inline-start: 12px; border-inline-start: 3px solid var(--rule); color: var(--fg2); }
.prose hr { border: 0; border-top: 1px solid var(--rule); }
pre { margin: 0; padding: 10px 12px; background: var(--code); border-radius: 6px; font-size: 12.5px; line-height: 1.5; white-space: pre-wrap; overflow-wrap: anywhere; max-height: 480px; overflow: auto; }
.diff pre { border-radius: 0; }
.diff pre:first-child { border-radius: 6px 6px 0 0; }
.diff pre:last-child { border-radius: 0 0 6px 6px; }
.diff pre:only-child { border-radius: 6px; }
pre.del { background: var(--del-bg); color: var(--del-fg); }
pre.add { background: var(--add-bg); color: var(--add-fg); }
dl.fields { display: grid; grid-template-columns: max-content 1fr; gap: 2px 12px; margin: 0; font-size: 12.5px; }
dl.fields dt { color: var(--fg3); }
dl.fields dd { margin: 0; overflow-wrap: anywhere; }
ul.items { margin: 0; padding-inline-start: 18px; font-size: 12.5px; overflow-wrap: anywhere; }
footer { padding: 14px 26px; border-top: 1px solid var(--rule); font-size: 12px; color: var(--fg3); }
@media (max-width: 600px) {
  body { font-size: 14px; } main { margin: 0; border-radius: 0; }
  header, .timeline, footer { padding-inline: 14px; }
  .ev { grid-template-columns: 0 14px minmax(0, 1fr); gap: 0 8px; } .ts { visibility: hidden; }
  .ev::before { left: 14px; }
}
@media print {
  body { background: #fff; } main { margin: 0; max-width: none; border-radius: 0; overflow: visible; }
  /* The sheet has margins of its own. */
  header, .timeline, footer { padding-inline: 0; }
  details > :not(summary) { display: block; }
  /* WebKit moves a grid to the next page whole, so the time and the dot are placed beside plain text here. */
  .ev { display: block; padding-left: ${RAIL}px; } .ev::before { left: 70px; }
  .ts { position: absolute; left: 0; width: 52px; visibility: visible; }
  .nd { position: absolute; left: 65.5px; } .ev.tool .nd { left: 67.5px; }
  .brief, .ev.tool:not(:has([open])), .photo, thead, tr { break-inside: avoid; }
  p, li, pre { orphans: 2; widows: 2; } pre { max-height: none; break-inside: auto; }
  thead, .who, .prose :is(h1, h2, h3, h4) { break-after: avoid; }
  /* WebKit does not heed that, so a name or a heading also holds the place of the first lines below it. */
  .prose :is(h1, h2, h3, h4) { --held: 75px; break-inside: avoid; padding-bottom: var(--held); margin-bottom: calc(0.4em - var(--held)); }
  .prose :is(h1, h2, h3, h4):has(+ :is(h1, h2, h3, h4)) { --held: 125px; }
  .prose :is(h1, h2, h3, h4):has(+ table) { --held: 150px; }
  .ev:not(.brief) .who { break-inside: avoid; padding-bottom: 110px; margin-bottom: -106px; }
  pre, .prose table { overflow: visible; }
  /* The PDF export's own styles color the headings and draw lines around the cells. */
  h1, h2, h3, h4 { font-family: inherit; color: inherit; }
  /* At the end, the date or the room below the last line could take one more page for itself. So the date goes to the top. */
  main { position: relative; padding-top: 14px; }
  footer { position: absolute; top: 0; padding: 0; border: 0; font-size: 11px; line-height: 14px; }
  .timeline, .ev:last-child .ct { padding-bottom: 0; }
  /* Closed, it is a line that says nothing, and it could be the only one on the last page. */
  .metrics:not([open]) { display: none; }
  /* Every table as paperTables.ts laid it out. With fixed columns none can run off the page, whatever its size. */
  .prose table { display: table; table-layout: fixed; width: min(100%, var(--width)); font-size: var(--letters); }
  .prose :is(th, td) { padding: 5px var(--padding); }
  .prose col { width: var(--share); }
  .prose .long-word { display: inline; }
  .ct > .prose > table.wide { position: relative; width: min(100% + ${RAIL}px, var(--width)); margin-left: -${RAIL}px; background: var(--base); }
  /* WebKit tears rows at the page edge, so there each is a grid in a line of its own. No other engine knows this property. */
  @supports (hanging-punctuation: first) {
    .prose table:not(.tall) { display: block; orphans: 2; widows: 2; }
    .prose table:not(.tall) :is(thead, tbody) { display: contents; }
    .prose table:not(.tall) colgroup { display: none; }
    .prose table:not(.tall) tr { display: inline-grid; grid-template-columns: var(--columns); width: 100%; margin-bottom: -1px; vertical-align: top; }
    .prose table:not(.tall) :is(th, td) { min-width: 0; }
    .prose table:not(.tall) :is(th, td):not(:first-child) { border-left: 0; }
  }
}
`;

function htmlBlock(block: Block): string {
  const title = `<h4>${escapeHtml(block.title)}</h4>`;
  if (block.kind === "prose") return `<div class="block">${title}<div class="prose">${markdownHtml(block.text)}</div></div>`;
  if (block.kind === "code") return `<div class="block">${title}<pre>${escapeHtml(block.text)}</pre></div>`;
  if (block.kind === "diff") {
    const removed = block.before ? `<pre class="del">${escapeHtml(block.before.split(/\r?\n/).map((line) => `- ${line}`).join("\n"))}</pre>` : "";
    const added = block.after ? `<pre class="add">${escapeHtml(block.after.split(/\r?\n/).map((line) => `+ ${line}`).join("\n"))}</pre>` : "";
    return `<div class="block diff">${title}${removed}${added}</div>`;
  }
  if (block.kind === "fields") {
    const rows = block.rows.map(([key, value]) => `<dt>${escapeHtml(key)}</dt><dd>${escapeHtml(value)}</dd>`).join("");
    return `<div class="block">${title}<dl class="fields">${rows}</dl></div>`;
  }
  const items = block.items.map((item) => `<li>${escapeHtml(item)}</li>`).join("");
  return `<div class="block">${title}<ul class="items">${items}</ul></div>`;
}

/** One point on the rail: the time or turn number beside it, a dot, then what happened. */
function event(kind: string, gutter: string, content: string): string {
  return `<div class="ev ${kind}"><div class="ts mono">${escapeHtml(gutter)}</div><div class="nd"></div><div class="ct">${content}</div></div>`;
}

function htmlStep(step: StepView): string {
  const status = `<span class="st">${step.failed ? "failed" : "\u2713"}</span>`;
  const row = `<span class="tn mono">${escapeHtml(step.label)}</span><span class="sm">${escapeHtml(step.summary)}</span>${status}`;
  const gutter = step.tookMs !== undefined ? seconds(step.tookMs) : "";
  const kind = `tool${step.failed ? " failed" : ""}`;
  if (step.blocks.length === 0) return event(kind, gutter, `<div class="row">${row}</div>`);
  const inner = step.blocks.map(htmlBlock).join("");
  return event(kind, gutter, `<details class="step"><summary class="row">${row}</summary><div class="inner">${inner}</div></details>`);
}

function htmlNotes(body: Body): string {
  const parts = body.notes.map((note) => `<p class="note">${escapeHtml(note)}</p>`);
  if (body.attachments.length > 0) parts.push(`<p class="note">Attached: ${escapeHtml(body.attachments.join(", "))}</p>`);
  for (const { name, source } of body.pictures) parts.push(`<img class="photo" src="${escapeHtml(source)}" alt="${escapeHtml(name)}">`);
  return parts.join("");
}

function htmlMetrics(body: Body): string {
  if (body.metrics.length === 0) return "";
  const rows = body.metrics.map(([key, value]) => `<dt>${escapeHtml(key)}</dt><dd>${escapeHtml(value)}</dd>`).join("");
  return `<details class="fold metrics"><summary>Metrics</summary><div class="inner"><dl class="fields">${rows}</dl></div></details>`;
}

/** Short enough to stay on one sheet of paper, with a picture or two. */
function isBrief({ text, pictures }: Body): boolean {
  return text.length <= 600 && text.split("\n").length <= 12 && pictures.length <= 2;
}

/** A reply's events: thinking and each tool call on the rail, then the answer itself. */
function htmlReply(heading: string, body: Body): string {
  const parts: string[] = [];
  if (body.thinking) {
    const thought = `<details class="step"><summary class="row"><span class="tn mono">thinking</span><span class="sm">${escapeHtml(oneLine(body.thinking))}</span></summary><div class="inner">${htmlBlock(thoughtBlock(body.thinking))}</div></details>`;
    parts.push(event("tool", "", thought));
  }
  for (const step of body.steps) parts.push(htmlStep(step));
  const facts = replyFacts(body);
  const who = `<div class="who">${escapeHtml(heading)}${facts.length > 0 ? `<span>${escapeHtml(facts.join(" · "))}</span>` : ""}</div>`;
  const text = body.text ? `<div class="prose">${markdownHtml(body.text)}</div>` : "";
  parts.push(event(isBrief(body) ? "assistant brief" : "assistant", body.totalMs ? seconds(body.totalMs) : "", `${who}${htmlNotes(body)}${text}${htmlMetrics(body)}`));
  return parts.join("");
}

function htmlMessage(message: MessageView, turn: number): string {
  let html: string;
  if (message.role === "assistant") {
    html = htmlReply(message.heading, message);
  } else {
    const text = message.text ? `<div class="bubble prose">${markdownHtml(message.text, true)}</div>` : "";
    const kind = `${message.role === "user" ? "user" : "system"}${isBrief(message) ? " brief" : ""}`;
    html = event(kind, message.role === "user" ? `#${turn}` : "", `<div class="who">${escapeHtml(message.heading)}</div>${htmlNotes(message)}${text}`);
  }
  const extras: string[] = message.alternates.map(
    (alternate) => `<details class="fold"><summary>${escapeHtml(alternate.label)}</summary><div class="inner">${htmlReply(message.heading, alternate.body)}</div></details>`,
  );
  if (message.tail.length > 0) {
    const next = message.tail.map((item, position) => htmlMessage(item, position + 1)).join("");
    extras.push(`<details class="fold"><summary>Conversation after this version</summary><div class="inner">${next}</div></details>`);
  }
  if (extras.length > 0) html += event("system", "", extras.join(""));
  return html;
}

/** A whole conversation as one self-contained HTML page: no scripts, no remote files, light and dark.
 * Messages and tool calls sit on a timeline; tool detail stays folded until it is opened. */
export function chatToHtml(session: ChatSession, options: TranscriptOptions = {}): string {
  const view = transcriptView(session, options);

  const stats = statParts(view.stats)
    .map(([value, label]) => `<div><b>${escapeHtml(value)}</b>${escapeHtml(label)}</div>`)
    .join("");
  const plan =
    view.plan.length > 0
      ? `<ul class="plan" aria-label="Plan">${view.plan
          .map((item) => `<li class="${item.status === "done" ? "done" : ""}">${escapeHtml(oneLine(item.text))}</li>`)
          .join("")}</ul>`
      : "";
  let turn = 0;
  const messages =
    view.messages.length > 0
      ? view.messages.map((message) => htmlMessage(message, message.role === "user" ? ++turn : turn)).join("")
      : `<p class="note">This conversation is empty.</p>`;
  const condensed = view.condensed ? " · Part of this conversation had been condensed into notes for the model." : "";

  return [
    "<!doctype html>",
    `<html lang="en"><head><meta charset="utf-8">`,
    `<meta name="viewport" content="width=device-width, initial-scale=1">`,
    `<meta name="generator" content="Draggy">`,
    `<title>${escapeHtml(view.title)}</title>`,
    `<style>${STYLE}</style></head><body><main>`,
    `<header><h1>${escapeHtml(view.title)}</h1><div class="stats">${stats}</div>${plan}</header>`,
    `<div class="timeline">${messages}</div>`,
    `<footer>Exported from Draggy on ${escapeHtml(view.date)}${escapeHtml(condensed)}</footer>`,
    "</main></body></html>",
    "",
  ].join("\n");
}

/** The text of a Markdown or HTML export, the same whether it is saved to a file or copied. */
export function transcriptText(session: ChatSession, format: "md" | "html", options: TranscriptOptions = {}): string {
  return format === "md" ? chatToMarkdown(session, options) : chatToHtml(session, options);
}

/** The default file name for an export: the title and date, with the format's extension. */
export function transcriptFilename(session: ChatSession, format: ExportFormat, now = new Date()): string {
  return exportFilename(session, now).replace(/\.md$/, `.${format}`);
}

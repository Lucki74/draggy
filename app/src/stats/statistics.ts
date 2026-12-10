import { parseRef } from "../ai/providers";
import type { MetricGroup, MetricRow, MetricSummary, MetricUnit } from "../types";
import type { LegacyPrice, LocalPrice } from "./pricing";

/** The Statistics tab as arithmetic over the store's per-bucket sums, so the page only lays numbers out. */

export type StatsPeriod = "7d" | "30d" | "12m" | "all";

const DAY_MS = 24 * 60 * 60 * 1000;

/** The first instant a period covers; 12 months start on the first of the month eleven months back. */
export function periodStart(period: StatsPeriod, now: number): number {
  if (period === "7d") return now - 7 * DAY_MS;
  if (period === "30d") return now - 30 * DAY_MS;
  if (period === "12m") {
    const date = new Date(now);
    return new Date(date.getFullYear(), date.getMonth() - 11, 1).getTime();
  }
  return 0;
}

/** The period of the same length just before, for the "vs previous" figure; none for 12 months and all time. */
export function previousSpan(period: StatsPeriod, now: number): [number, number] | null {
  if (period !== "7d" && period !== "30d") return null;
  const since = periodStart(period, now);
  return [since - (now - since), since];
}

export interface Figures {
  replies: number;
  input: number;
  output: number;
  /** Billed plus plan-covered replies at API prices. */
  costMicros: number;
  billedMicros: number;
  /** The billed part was priced from model names. */
  billedEstimated: boolean;
  /** Local replies at the price of the cloud model they are built on. */
  cloudMicros: number;
  /** Part of the cost is an estimate: plan replies, or rows priced from their model name. */
  estimated: boolean;
  /** Replies and written tokens of the turns that ran to the end, the only ones the speed figures use. */
  timedReplies: number;
  timedOutput: number;
  responseMs: number;
  firstTokenMs: number;
  firstTokenCount: number;
}

export const ZERO: Figures = {
  replies: 0,
  input: 0,
  output: 0,
  costMicros: 0,
  billedMicros: 0,
  billedEstimated: false,
  cloudMicros: 0,
  estimated: false,
  timedReplies: 0,
  timedOutput: 0,
  responseMs: 0,
  firstTokenMs: 0,
  firstTokenCount: 0,
};

function add(into: Figures, more: Figures): Figures {
  return {
    replies: into.replies + more.replies,
    input: into.input + more.input,
    output: into.output + more.output,
    costMicros: into.costMicros + more.costMicros,
    billedMicros: into.billedMicros + more.billedMicros,
    billedEstimated: into.billedEstimated || more.billedEstimated,
    cloudMicros: into.cloudMicros + more.cloudMicros,
    estimated: into.estimated || more.estimated,
    timedReplies: into.timedReplies + more.timedReplies,
    timedOutput: into.timedOutput + more.timedOutput,
    responseMs: into.responseMs + more.responseMs,
    firstTokenMs: into.firstTokenMs + more.firstTokenMs,
    firstTokenCount: into.firstTokenCount + more.firstTokenCount,
  };
}

export const sumFigures = (list: Figures[]): Figures => list.reduce(add, ZERO);

/** Money never charged: plan replies at API prices and local replies at the price of their cloud model. */
export const unbilledMicros = (figures: Figures) => figures.costMicros - figures.billedMicros + figures.cloudMicros;

export interface Pricers {
  priceLegacy?: (row: MetricRow) => LegacyPrice;
  priceLocal?: (row: MetricRow) => LocalPrice | null;
}

/** One group as a single row, so the per-row pricers price it; prices are linear in the token counts. */
function asRow(group: MetricGroup): MetricRow {
  return {
    recordedAt: 0,
    model: group.model,
    promptTokens: group.promptTokens,
    responseTokens: group.responseTokens,
    responseMs: group.responseMs,
    firstTokenMs: null,
    loadMs: 0,
    taskMs: 0,
    loops: 1,
    tools: {},
    inputTokens: group.inputTokens,
    cacheReadTokens: group.cacheReadTokens,
    cacheWriteTokens: group.cacheWriteTokens,
    outputTokens: group.outputTokens,
    reasoningTokens: group.reasoningTokens,
  };
}

export type ModelKind = "billed" | "account" | "local" | null;

/** A group's figures and who answered it, priced the way the cost summary prices a row. */
export function priceGroup(group: MetricGroup, pricers: Pricers): { kind: ModelKind; providerId: string | null; figures: Figures } {
  let kind: ModelKind = (group.kind as ModelKind) ?? null;
  let providerId = group.providerId ?? null;
  let micros = group.priced > 0 ? (group.costMicros ?? 0) : null;
  let estimated = group.estimated;
  if (kind === null) {
    const legacy = pricers.priceLegacy?.(asRow(group)) ?? null;
    if (legacy) {
      kind = legacy.kind;
      providerId = legacy.providerId;
      micros = legacy.kind === "local" ? null : legacy.micros;
      estimated = true;
    }
  }
  const local = kind === "local" || (kind === null && parseRef(group.model).kind === "builtin");
  const figures: Figures = {
    replies: group.replies,
    input: group.promptTokens,
    output: group.responseTokens,
    costMicros: local ? 0 : (micros ?? 0),
    billedMicros: kind === "billed" ? (micros ?? 0) : 0,
    billedEstimated: kind === "billed" && estimated,
    cloudMicros: local ? (pricers.priceLocal?.(asRow(group))?.micros ?? 0) : 0,
    estimated: kind === "account" || estimated,
    timedReplies: group.timedReplies,
    timedOutput: group.timedTokens,
    responseMs: group.responseMs,
    firstTokenMs: group.firstTokenMs,
    firstTokenCount: group.firstTokenCount,
  };
  return { kind: local ? "local" : kind, providerId, figures };
}

export interface ModelLine {
  /** The model as recorded, such as "@anthropic/claude-sonnet-4-5". */
  key: string;
  /** What the page shows: the model id without its provider. */
  name: string;
  providerId: string | null;
  /** The provider's type, for its logo; filled in by the page, which knows the providers. */
  providerType: string | null;
  /** The Hugging Face organization of a local model's base repo, for its avatar. */
  org: string | null;
  local: boolean;
  figures: Figures;
  /** Index into the series colours, or null for the shared colour of the rest. */
  slot: number | null;
}

export interface Bucket {
  key: string;
  start: number;
  end: number;
  byModel: Map<string, Figures>;
}

export interface Statistics {
  unit: MetricUnit;
  models: ModelLine[];
  buckets: Bucket[];
  total: Figures;
  chats: number;
  firstAt: number | null;
  recordedSince: number | null;
}

/** How many models keep a colour of their own; the rest share one. */
export const SERIES = 5;

/** A model's row name. A split GGUF's part counter goes; the quantization stays, so each keeps its own row. */
export function displayName(model: string): string {
  const ref = parseRef(model);
  if (ref.kind === "remote") return ref.modelId || ref.instanceId;
  const name = ref.file.replace(/\.gguf$/i, "").split(/[\\/]/).pop() ?? ref.file;
  return name.replace(/-\d{5}-of-\d{5}$/i, "");
}

const pad = (value: number) => String(value).padStart(2, "0");

/** The bucket a local time falls in, written as the store writes it. */
export function bucketKey(ms: number, unit: MetricUnit): string {
  const date = new Date(ms);
  const day = `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
  if (unit === "hour") return `${day} ${pad(date.getHours())}`;
  if (unit === "day") return day;
  return day.slice(0, 7);
}

function step(date: Date, unit: MetricUnit): Date {
  if (unit === "hour") return new Date(date.getFullYear(), date.getMonth(), date.getDate(), date.getHours() + 1);
  if (unit === "day") return new Date(date.getFullYear(), date.getMonth(), date.getDate() + 1);
  return new Date(date.getFullYear(), date.getMonth() + 1, 1);
}

function floorTo(ms: number, unit: MetricUnit): Date {
  const date = new Date(ms);
  if (unit === "month") return new Date(date.getFullYear(), date.getMonth(), 1);
  return new Date(date.getFullYear(), date.getMonth(), date.getDate());
}

/** Every bucket the chart draws: hours from the first day with data to the end of today, days over the period,
 * months over twelve months or since the first one with data, so a quiet stretch shows as zero. */
export function bucketSpan(unit: MetricUnit, period: StatsPeriod, since: number, firstAt: number, now: number): { key: string; start: number; end: number }[] {
  const fullPeriod = unit === (period === "12m" ? "month" : "day") && period !== "all";
  const from = fullPeriod ? since : firstAt;
  const end = unit === "hour" ? step(floorTo(now, "day"), "day").getTime() : step(floorTo(now, unit), unit).getTime();
  const out: { key: string; start: number; end: number }[] = [];
  for (let cursor = floorTo(from, unit); cursor.getTime() < end && out.length < 2000; ) {
    const next = step(cursor, unit);
    out.push({ key: bucketKey(cursor.getTime(), unit), start: cursor.getTime(), end: next.getTime() });
    cursor = next;
  }
  return out;
}

/** The page's figures from the store's summary of one period. */
export function buildStatistics(summary: MetricSummary, period: StatsPeriod, since: number, now: number, pricers: Pricers): Statistics {
  const models = new Map<string, ModelLine>();
  const byBucket = new Map<string, Map<string, Figures>>();
  for (const group of summary.groups) {
    const { kind, providerId, figures } = priceGroup(group, pricers);
    const line = models.get(group.model) ?? {
      key: group.model,
      name: displayName(group.model),
      providerId,
      providerType: null,
      org: null,
      local: kind === "local",
      figures: ZERO,
      slot: null,
    };
    line.figures = add(line.figures, figures);
    models.set(group.model, line);
    const bucket = byBucket.get(group.bucket) ?? new Map<string, Figures>();
    bucket.set(group.model, add(bucket.get(group.model) ?? ZERO, figures));
    byBucket.set(group.bucket, bucket);
  }
  const ordered = [...models.values()].sort(
    (a, b) => b.figures.costMicros - a.figures.costMicros || b.figures.replies - a.figures.replies || a.name.localeCompare(b.name),
  );
  ordered.forEach((line, index) => (line.slot = index < SERIES ? index : null));
  const span = summary.firstAt === null ? [] : bucketSpan(summary.unit, period, since, summary.firstAt, now);
  return {
    unit: summary.unit,
    models: ordered,
    buckets: span.map((entry) => ({ ...entry, byModel: byBucket.get(entry.key) ?? new Map() })),
    total: sumFigures(ordered.map((line) => line.figures)),
    chats: summary.chats,
    firstAt: summary.firstAt,
    recordedSince: summary.recordedSince,
  };
}

/** Generated tokens over generating time, so a long reply weighs more than a short one. */
export const writingSpeed = (figures: Figures) => (figures.responseMs > 0 ? (figures.timedOutput / figures.responseMs) * 1000 : 0);

export const firstToken = (figures: Figures) => (figures.firstTokenCount > 0 ? figures.firstTokenMs / figures.firstTokenCount : null);

/** Average time from sending to the last token: the first-token wait plus the writing. */
export const responseTime = (figures: Figures) =>
  figures.timedReplies > 0 ? (figures.firstTokenMs + figures.responseMs) / figures.timedReplies : null;

/** A share as a whole percent, or null when there is nothing to compare with. */
export function change(now: number, before: number): number | null {
  if (!(before > 0)) return null;
  return Math.round(((now - before) / before) * 100);
}

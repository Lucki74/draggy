import { describe, expect, it } from "vitest";
import { bucketKey, bucketSpan, buildStatistics, displayName, periodStart, previousSpan, priceGroup, responseTime, SERIES, writingSpeed } from "../stats/statistics";
import { limitLabel, resetText } from "../stats/format";
import type { AccountLimit, MetricGroup, MetricSummary } from "../types";

const at = (month: number, day: number, hour = 12, minute = 0) => new Date(2026, month - 1, day, hour, minute).getTime();
const NOW = at(12, 2, 15, 20);

const group = (over: Partial<MetricGroup> = {}): MetricGroup => ({
  bucket: "2026-12-02",
  model: "@anthropic/claude-sonnet-4-5",
  providerId: "anthropic",
  kind: "billed",
  replies: 3,
  promptTokens: 3000,
  responseTokens: 300,
  inputTokens: 3000,
  cacheReadTokens: 0,
  cacheWriteTokens: 0,
  outputTokens: 300,
  reasoningTokens: 0,
  costMicros: 9000,
  priced: 3,
  estimated: false,
  timedReplies: 3,
  timedTokens: 300,
  responseMs: 6000,
  firstTokenMs: 1200,
  firstTokenCount: 3,
  ...over,
});

describe("the buckets the chart draws", () => {
  it("draws hours from the first day with data to the end of today while there is less than a week", () => {
    const span = bucketSpan("hour", "30d", periodStart("30d", NOW), at(11, 29, 22, 10), NOW);
    expect(span).toHaveLength(4 * 24);
    expect(span[0].key).toBe("2026-11-29 00");
    expect(span.at(-1)?.key).toBe("2026-12-02 23");
    expect(bucketSpan("hour", "30d", 0, at(12, 2, 10, 42), NOW)).toHaveLength(24);
  });

  it("draws every day of a 7 or 30 day period, and every month of twelve", () => {
    const days = bucketSpan("day", "30d", periodStart("30d", NOW), at(11, 3), NOW);
    expect(days[0].key).toBe(bucketKey(periodStart("30d", NOW), "day"));
    expect(days.at(-1)?.key).toBe("2026-12-02");
    const months = bucketSpan("month", "12m", periodStart("12m", NOW), at(3, 4), NOW);
    expect(months.map((entry) => entry.key)).toEqual(Array.from({ length: 12 }, (_, i) => `2026-${String(i + 1).padStart(2, "0")}`));
  });

  it("starts all time at the first month with data, and days at the first day when a long period has little data", () => {
    expect(bucketSpan("month", "all", 0, at(10, 15), NOW).map((entry) => entry.key)).toEqual(["2026-10", "2026-11", "2026-12"]);
    expect(bucketSpan("day", "12m", periodStart("12m", NOW), at(11, 20), NOW)).toHaveLength(13);
  });

  it("compares 7 and 30 days with the span just before, and nothing longer", () => {
    expect(previousSpan("7d", NOW)).toEqual([NOW - 14 * 86_400_000, NOW - 7 * 86_400_000]);
    expect(previousSpan("12m", NOW)).toBeNull();
    expect(previousSpan("all", NOW)).toBeNull();
  });
});

describe("pricing the store's sums", () => {
  it("counts a stopped turn's tokens and cost but leaves it out of speed and response time", () => {
    // Four replies, one stopped after writing 50 tokens: the store sums it into spend, never into the timed figures.
    const figures = priceGroup(group({ replies: 4, responseTokens: 350, outputTokens: 350, costMicros: 12_000, priced: 4 }), {}).figures;
    expect(figures).toMatchObject({ replies: 4, output: 350, billedMicros: 12_000, timedReplies: 3, timedOutput: 300 });
    expect(writingSpeed(figures)).toBe(50);
    expect(responseTime(figures)).toBe(2400);
  });

  it("keeps a recorded cost and counts plan replies as an estimate", () => {
    expect(priceGroup(group(), {}).figures).toMatchObject({ costMicros: 9000, billedMicros: 9000, estimated: false });
    const plan = priceGroup(group({ kind: "account", providerId: "claude" }), {});
    expect(plan.figures).toMatchObject({ costMicros: 9000, billedMicros: 0, estimated: true });
  });

  it("prices rows from before costs were kept from their summed tokens, as an estimate", () => {
    const old = group({ kind: null, providerId: null, costMicros: null, priced: 0 });
    const priced = priceGroup(old, { priceLegacy: (row) => ({ kind: "billed", providerId: "anthropic", micros: row.promptTokens + row.responseTokens }) });
    expect(priced).toMatchObject({ kind: "billed", providerId: "anthropic", figures: { costMicros: 3300, estimated: true } });
    expect(priceGroup(old, { priceLegacy: () => null }).figures.costMicros).toBe(0);
  });

  it("costs nothing for a local model and prices it at its cloud model's rates", () => {
    const local = group({ model: "qwen3.6-27b-q4_k_m.gguf", providerId: null, kind: "local", costMicros: null, priced: 0 });
    const priced = priceGroup(local, { priceLocal: (row) => ({ micros: row.inputTokens! * 2, priceId: "qwen/qwen3.6-27b" }) });
    expect(priced).toMatchObject({ kind: "local", figures: { costMicros: 0, cloudMicros: 6000 } });
    expect(displayName(local.model)).toBe("qwen3.6-27b-q4_k_m");
    expect(displayName("models/Qwen4-35B-A3B-Q8_0-00001-of-00002.gguf")).toBe("Qwen4-35B-A3B-Q8_0");
    expect(displayName("@anthropic/claude-sonnet-4-5")).toBe("claude-sonnet-4-5");
  });
});

describe("the page's figures", () => {
  it("sums each model, orders by cost, and gives the first five a colour of their own", () => {
    const groups = [
      ...Array.from({ length: 6 }, (_, i) => group({ model: `@openai/m${i}`, costMicros: 1000 * (i + 1), bucket: "2026-12-01" })),
      group({ model: "@openai/m0", costMicros: 500, bucket: "2026-12-02" }),
    ];
    const summary: MetricSummary = { unit: "day", firstAt: at(12, 1), recordedSince: at(3, 4), chats: 4, groups };
    const stats = buildStatistics(summary, "7d", periodStart("7d", NOW), NOW, {});
    expect(stats.models.map((line) => line.name)).toEqual(["m5", "m4", "m3", "m2", "m1", "m0"]);
    expect(stats.models.map((line) => line.slot)).toEqual([0, 1, 2, 3, 4, null]);
    expect(SERIES).toBe(5);
    expect(stats.models.find((line) => line.name === "m0")?.figures).toMatchObject({ replies: 6, costMicros: 1500 });
    expect(stats.total.replies).toBe(21);
    expect(stats.buckets).toHaveLength(8);
    expect(stats.buckets.at(-1)?.byModel.get("@openai/m0")?.costMicros).toBe(500);
    expect(stats.buckets[0].byModel.size).toBe(0);
  });
});

describe("plan limit wording", () => {
  const limit = (over: Partial<AccountLimit>): AccountLimit => ({ id: "seven_day", kind: "weekly", model: null, usedPercent: 50, resetsAt: null, windowMins: 10_080, spend: null, ...over });
  const t = (key: string) => ({ planWeek: "Week", planMonth: "Month", planExtraUsage: "Extra usage", usageHours: "{count} h", planResets: "Resets {when}", planResetsIn: "Resets in {count} min" })[key] ?? key;
  const look = { t, locale: "en-US", money: String };

  it("names each window the plan reports", () => {
    expect(limitLabel(limit({ id: "five_hour", kind: "session", windowMins: 300 }), t)).toBe("5 h");
    expect(limitLabel(limit({}), t)).toBe("Week");
    expect(limitLabel(limit({ id: "seven_day_fable", model: "Fable" }), t)).toBe("Week · Fable");
    expect(limitLabel(limit({ id: "extra", kind: "monthly", windowMins: null }), t)).toBe("Extra usage");
    expect(limitLabel(limit({ id: "individual", kind: "monthly", windowMins: null }), t)).toBe("Month");
  });

  it("says when a window resets: minutes, a time today, a weekday, then a date", () => {
    const seconds = (ms: number) => ms / 1000;
    expect(resetText(seconds(NOW + 38 * 60_000), NOW, look)).toBe("Resets in 38 min");
    expect(resetText(seconds(at(12, 2, 17, 55)), NOW, look)).toBe("Resets 5:55 PM");
    expect(resetText(seconds(at(12, 4, 19)), NOW, look)).toBe("Resets Fri 7:00 PM");
    expect(resetText(seconds(at(12, 9, 19)), NOW, look)).toBe("Resets Dec 9");
    expect(resetText(seconds(NOW - 1000), NOW, look)).toBe("");
  });
});

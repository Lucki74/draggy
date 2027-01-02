import { formatTokenCount } from "../agent/contextBreakdown";
import { fill } from "../onboarding/text";
import type { AccountLimit, MetricUnit } from "../types";
import { responseTime, type Figures, type ModelLine, type Statistics } from "./statistics";

/** What every piece of the page formats with. */
export interface Look {
  t: (key: string) => string;
  locale: string | undefined;
  /** Micros in the display currency; `estimated` marks it with a tilde, `short` leaves the cents off a whole amount. */
  money: (micros: number, estimated?: boolean, short?: boolean) => string;
}

export const tokens = formatTokenCount;

export function duration(ms: number, look: Look): string {
  const value = Math.max(0, ms);
  const number = (n: number, digits = 0) => n.toLocaleString(look.locale, { maximumFractionDigits: digits });
  if (value < 1000) return fillText(look.t("statsMs"), { count: number(Math.round(value)) });
  if (value < 60_000) return fillText(look.t("statsSeconds"), { count: number(value / 1000, 1) });
  const seconds = Math.round(value / 1000);
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  if (hours > 0) return fillText(look.t("statsHoursMinutes"), { hours: number(hours), minutes: number(minutes) });
  return seconds % 60 > 0
    ? fillText(look.t("statsMinutesSeconds"), { minutes: number(minutes), seconds: number(seconds % 60) })
    : fillText(look.t("statsMinutes"), { count: number(minutes) });
}

export const seriesColor = (slot: number | null) => (slot === null ? "var(--series-other)" : `var(--series-${slot + 1})`);

/** "Dec 2, 2 PM–3 PM", "Nov 30" or "Oct 2026": the span a bar covers. */
export function bucketLabel(start: number, end: number, unit: MetricUnit, locale: string | undefined): string {
  const day = new Intl.DateTimeFormat(locale, { month: "short", day: "numeric" });
  if (unit === "month") return new Intl.DateTimeFormat(locale, { month: "short", year: "numeric" }).format(start);
  if (unit === "day") return day.format(start);
  const hour = new Intl.DateTimeFormat(locale, { hour: "numeric" });
  return `${day.format(start)}, ${hour.format(start)}–${hour.format(end)}`;
}

/** A model's cost as the page shows it: a dash or "free" for local models, a tilde on estimates. */
export function costText(line: Pick<ModelLine, "local">, figures: Figures, look: Look, local: "dash" | "free"): string {
  if (line.local) return local === "dash" ? "–" : look.t("statsFree");
  return look.money(figures.costMicros, figures.estimated);
}

/** The readout rows every model mark shares. */
export function figurePairs(line: Pick<ModelLine, "local">, figures: Figures, look: Look): [string, string][] {
  const time = responseTime(figures);
  return [
    [look.t("statsTurns"), figures.replies.toLocaleString(look.locale)],
    [look.t("costInput"), tokens(figures.input)],
    [look.t("costOutput"), tokens(figures.output)],
    [look.t("statsCost"), costText(line, figures, look, "free")],
    [look.t("statsResponseTime"), time === null ? "–" : duration(time, look)],
  ];
}

export const speedText = (perSecond: number, look: Look) =>
  `${perSecond.toLocaleString(look.locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 })} ${look.t("tokensPerSecondShort")}`;

export const percent = (share: number) => `${Math.round(share)}%`;

export const fillText = fill;

export type ChartMetric = "cost" | "tokens";

export const chartTitle = (metric: ChartMetric, unit: Statistics["unit"], t: Look["t"]) =>
  metric === "cost" ? t(`statsCostPer_${unit}`) : t(`statsTokensPer_${unit}`);

const HOUR_MS = 60 * 60 * 1000;

/** "5 h", "Week", "Week · Fable", "Extra usage": built here so each language words its own windows. */
export function limitLabel(limit: AccountLimit, t: Look["t"]): string {
  if (limit.spend || limit.id === "extra") return t("planExtraUsage");
  const mins = limit.windowMins ?? 0;
  const base =
    limit.kind === "monthly"
      ? t("planMonth")
      : limit.kind === "weekly"
        ? t("planWeek")
        : fillText(t("usageHours"), { count: String(Math.round(mins / 60) || 5) });
  return limit.model ? `${base} · ${limit.model}` : base;
}

/** When a window starts over: in minutes within the hour, the time today, the weekday this week, else the date. */
export function resetText(resetsAt: number, now: number, look: Look): string {
  const at = resetsAt * 1000;
  const left = at - now;
  if (left <= 0) return "";
  if (left < HOUR_MS) return fillText(look.t("planResetsIn"), { count: String(Math.max(1, Math.round(left / 60_000))) });
  const time = new Intl.DateTimeFormat(look.locale, { hour: "numeric", minute: "2-digit" }).format(at);
  const sameDay = new Date(at).toDateString() === new Date(now).toDateString();
  const when = sameDay
    ? time
    : left < 6 * 24 * HOUR_MS
      ? `${new Intl.DateTimeFormat(look.locale, { weekday: "short" }).format(at)} ${time}`
      : new Intl.DateTimeFormat(look.locale, { month: "short", day: "numeric" }).format(at);
  return fillText(look.t("planResets"), { when });
}

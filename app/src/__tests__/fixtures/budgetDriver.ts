// Budget fixtures: the spend cap's rules, driven through src/stats/budget.ts and budgetGuard.ts. A case runs in a
// fixed-offset zone so local midnight is the same on every machine; core/crates/agent/src/budget.rs takes that offset.
import { vi } from "vitest";
import { translate } from "../../i18n";
import { budgetMessage, checkBudget, dollars, periodStart, spendSince, BUDGET_ERROR_PREFIX, BUDGET_WARN_RATIO } from "../../stats/budget";
import type { BudgetPeriod, BudgetStatus } from "../../stats/budget";
import { budgetStop, runningSpend } from "../../stats/budgetGuard";
import { createTurnPricer } from "../../stats/pricing";
import type { PriceTable } from "../../stats/cost";
import type { GenerationMetrics } from "../../llama";
import type { RunningSpend } from "../../stats/budgetGuard";
import type { BudgetSettings, MetricRow, ProviderInstance } from "../../types";

type Json = Record<string, unknown>;

/** Money for `budgetMessage`, written alike on both sides. `budgetStop` writes US dollars in en-US whatever the locale. */
const fixtureMoney = (micros: number) => `${micros} micros`;

/** Etc/GMT zones name the offset with the opposite sign: Etc/GMT+5 is five hours behind UTC. */
function zoneFor(offsetMinutes: number): string {
  if (offsetMinutes === 0) return "UTC";
  const hours = Math.abs(offsetMinutes) / 60;
  return `Etc/GMT${offsetMinutes > 0 ? "-" : "+"}${hours}`;
}

async function inZone<T>(offsetMinutes: number, run: () => Promise<T> | T): Promise<T> {
  const previous = process.env.TZ;
  process.env.TZ = zoneFor(offsetMinutes);
  try {
    return await run();
  } finally {
    if (previous === undefined) delete process.env.TZ;
    else process.env.TZ = previous;
  }
}

function inNamedZone<T>(zone: string, run: () => T): T {
  const previous = process.env.TZ;
  process.env.TZ = zone;
  try {
    return run();
  } finally {
    if (previous === undefined) delete process.env.TZ;
    else process.env.TZ = previous;
  }
}

/** Runs `run` as on a system whose locale is `locale`: an `Intl` formatter given no locale takes it, as the webview's do.
 * Node fixes its default locale at start, so the default is swapped for the case. */
async function inSystemLocale<T>(locale: string | undefined, run: () => Promise<T>): Promise<T> {
  if (!locale) return run();
  const System = Intl.NumberFormat;
  Intl.NumberFormat = function (locales?: Intl.LocalesArgument, options?: Intl.NumberFormatOptions) {
    return new System(locales ?? locale, options);
  } as typeof Intl.NumberFormat;
  try {
    return await run();
  } finally {
    Intl.NumberFormat = System;
  }
}

async function freshGuard(): Promise<typeof import("../../stats/budgetGuard")> {
  vi.resetModules();
  return import("../../stats/budgetGuard");
}

/** The failed reply's two lines as the window shows them in `language`: the headline its kind names and the sentence.
 * The case carries the words Rust gets from the window, so they are checked against the app's own first. */
async function budgetFailure(input: Json, rows: MetricRow[], now: number, budgets: BudgetSettings | undefined) {
  const language = input.language as string;
  const words = input.strings as Record<string, string>;
  const say = (key: string) => translate(language, key);
  for (const [key, text] of Object.entries(words)) {
    if (say(key) !== text) throw new Error(`the case's ${language} words for ${key} are not the app's: ${say(key)}`);
  }
  const guard = await freshGuard();
  const { budgetShown } = await import("../../stats/budget");
  const stop = await guard.budgetVerdict(input.model as string, budgets, [], sources(input, rows, now));
  if (!stop) throw new Error("the case does not stop the send");
  return { headline: say("errorKindBudget"), sentence: budgetShown(stop.status, say, stop.providerLabel) };
}

function sources(input: Json, rows: MetricRow[], now: number) {
  return { rows: async () => rows, instances: async () => (input.instances ?? []) as ProviderInstance[], now: () => now };
}

export async function budgetCase(input: Json): Promise<unknown> {
  const rows = (input.rows ?? []) as MetricRow[];
  const budgets = (input.budgets ?? undefined) as BudgetSettings | undefined;
  const now = input.now as number;
  const locale = (input.systemLocale ?? undefined) as string | undefined;
  // A named zone runs in that zone itself, clock changes included; Rust models the case's one change.
  if (input.op === "localPeriodStarts") {
    return inNamedZone(input.zone as string, () => ({ daily: periodStart(input.now as number, "daily"), monthly: periodStart(input.now as number, "monthly") }));
  }
  return inZone((input.utcOffsetMinutes ?? 0) as number, () => inSystemLocale(locale, async () => {
    switch (input.op) {
      case "constants":
        return { BUDGET_WARN_RATIO, BUDGET_ERROR_PREFIX };
      case "periodStart":
        return periodStart(now, input.period as BudgetPeriod);
      case "spendSince":
        return spendSince(rows, input.since as number, (input.providerId ?? undefined) as string | undefined);
      case "checkBudget":
        return checkBudget(rows, budgets, (input.providerId ?? null) as string | null, now);
      case "budgetMessage":
        return budgetMessage(input.status as BudgetStatus, fixtureMoney, (input.providerLabel ?? undefined) as string | undefined);
      case "dollars":
        return dollars(input.micros as number);
      case "budgetStop": {
        // A case on its own system loads the guard afresh, so no formatter an earlier case cached can stand in.
        const guard = locale ? await freshGuard() : { budgetStop };
        return guard.budgetStop(input.model as string, budgets, (input.running ?? []) as RunningSpend[], sources(input, rows, now));
      }
      case "budgetFailure":
        return budgetFailure(input, rows, now, budgets);
      case "passStop": {
        // The per-pass check as the task manager composes it: the turn pricer, then the budget with that counted.
        const pricer = createTurnPricer({
          table: async () => (input.table ?? null) as PriceTable | null,
          instances: async () => (input.instances ?? []) as ProviderInstance[],
        });
        const running = await runningSpend(input.turnModel as string, input.spent as GenerationMetrics[], pricer.price);
        return budgetStop(input.sending as string, budgets, running, sources(input, rows, now));
      }
      default:
        throw new Error(`no budget case for ${JSON.stringify(input)}`);
    }
  }));
}

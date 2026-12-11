// Budget fixtures: the spend cap's rules, driven through src/stats/budget.ts and budgetGuard.ts. A case runs in a
// fixed-offset zone so local midnight is the same on every machine; core/crates/agent/src/budget.rs takes that offset.
import { budgetMessage, checkBudget, periodStart, spendSince, BUDGET_ERROR_PREFIX, BUDGET_WARN_RATIO } from "../../stats/budget";
import type { BudgetPeriod, BudgetStatus } from "../../stats/budget";
import { budgetStop } from "../../stats/budgetGuard";
import type { RunningSpend } from "../../stats/budgetGuard";
import type { BudgetSettings, MetricRow, ProviderInstance } from "../../types";

type Json = Record<string, unknown>;

/** Money for `budgetMessage`, written alike on both sides. `budgetStop` writes US dollars in en-US. */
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

export async function budgetCase(input: Json): Promise<unknown> {
  const rows = (input.rows ?? []) as MetricRow[];
  const budgets = (input.budgets ?? undefined) as BudgetSettings | undefined;
  const now = input.now as number;
  return inZone((input.utcOffsetMinutes ?? 0) as number, async () => {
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
      case "budgetStop":
        return budgetStop(input.model as string, budgets, (input.running ?? []) as RunningSpend[], {
          rows: async () => rows,
          instances: async () => (input.instances ?? []) as ProviderInstance[],
          now: () => now,
          locale: "en-US",
        });
      default:
        throw new Error(`no budget case for ${JSON.stringify(input)}`);
    }
  });
}

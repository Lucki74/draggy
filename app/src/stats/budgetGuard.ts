/** Decides whether a send through `model` may go ahead under the user's budgets. Local models and account logins are
 * never stopped; a billed provider is stopped once a limit that covers it is spent. */

import { parseRef } from "../ai/providers";
import type { BudgetSettings, MetricRow, ProviderInstance } from "../types";
import { budgetMessage, checkBudget, periodStart } from "./budget";
import { costKindOf, formatMoney } from "./cost";

export interface BudgetSources {
  rows: (since: number) => Promise<MetricRow[]>;
  instances: () => Promise<readonly ProviderInstance[]>;
  now: () => number;
  locale?: string;
}

const appSources: BudgetSources = {
  rows: async (since) => (await window.draggy?.metrics?.list(since))?.rows ?? [],
  instances: async () => (await window.draggy?.providers?.list?.()) ?? [],
  now: () => Date.now(),
};

/** What the turn under way has spent on one model and not saved yet. */
export interface RunningSpend {
  model: string;
  costMicros: number;
}

/** The words to show when the send must stop, or null when it may go ahead. `running` is what the turn under way has
 * spent so far, which has no row yet, each counted against its own model's provider. A failed lookup lets the send through. */
export async function budgetStop(
  model: string,
  budgets: BudgetSettings | undefined,
  running: readonly RunningSpend[] = [],
  sources: BudgetSources = appSources,
): Promise<string | null> {
  if (!budgets?.enabled) return null;
  const ref = parseRef(model);
  if (ref.kind !== "remote") return null;

  const instance = (await sources.instances()).find((item) => item.id === ref.instanceId);
  if (costKindOf(instance?.kind) !== "billed") return null;

  const now = sources.now();
  // The month holds the day, so one read serves both limits.
  const rows = await sources.rows(periodStart(now, "monthly"));
  const unsaved = running.flatMap((spend) => {
    const spentOn = parseRef(spend.model);
    return spentOn.kind === "remote" && spend.costMicros > 0 ? [runningRow(spend.model, spentOn.instanceId, spend.costMicros, now)] : [];
  });
  const status = checkBudget([...rows, ...unsaved], budgets, ref.instanceId, now);
  if (status.state !== "blocked") return null;
  return budgetMessage(status, (micros) => formatMoney(micros, "USD", { locale: sources.locale }), instance?.label);
}

/** The turn under way as the row it will be saved as, so every limit counts it the way it counts saved turns. */
function runningRow(model: string, providerId: string, costMicros: number, now: number): MetricRow {
  return {
    recordedAt: now,
    model,
    promptTokens: 0,
    responseTokens: 0,
    responseMs: 0,
    firstTokenMs: null,
    loadMs: 0,
    taskMs: 0,
    loops: 1,
    tools: {},
    providerId,
    kind: "billed",
    costMicros,
  };
}

/** Decides whether a send through `model` may go ahead under the user's budgets. Local models and account logins are
 * never stopped; a billed provider is stopped once a limit that covers it is spent. */

import { parseRef } from "../ai/providers";
import type { GenerationMetrics } from "../llama";
import type { BudgetSettings, MetricRow, ProviderInstance, TurnCost } from "../types";
import { budgetMessage, checkBudget, dollars, periodStart, type BudgetStatus } from "./budget";
import { costKindOf } from "./cost";

export interface BudgetSources {
  rows: (since: number) => Promise<MetricRow[]>;
  instances: () => Promise<readonly ProviderInstance[]>;
  now: () => number;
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

/** What the turn under way has spent as the per-pass check counts it: each entry priced on its own model, as its row
 * will be, `turnModel` for one with none, and an unknown price counting nothing. */
export async function runningSpend(
  turnModel: string,
  spent: readonly GenerationMetrics[],
  price: (model: string, metrics: GenerationMetrics) => Promise<TurnCost>,
): Promise<RunningSpend[]> {
  return Promise.all(
    spent.map(async (metrics) => {
      const spentOn = metrics.model || turnModel;
      return { model: spentOn, costMicros: (await price(spentOn, metrics)).costMicros ?? 0 };
    }),
  );
}

/** A limit that stops a send: which one, and the provider it names. */
export interface BudgetStop {
  status: BudgetStatus;
  providerLabel?: string;
}

/** The English sentence of a stop, which the model and the local API read; null for none. */
export const budgetText = (stop: BudgetStop | null): string | null => (stop ? budgetMessage(stop.status, dollars, stop.providerLabel) : null);

/** The words to show when the send must stop, or null when it may go ahead. `running` is what the turn under way has
 * spent so far, which has no row yet, each counted against its own model's provider. A failed lookup lets the send through. */
export async function budgetStop(
  model: string,
  budgets: BudgetSettings | undefined,
  running: readonly RunningSpend[] = [],
  sources: BudgetSources = appSources,
): Promise<string | null> {
  return budgetText(await budgetVerdict(model, budgets, running, sources));
}

/** The limit that stops a send through `model`, or null when it may go ahead, as `budgetStop` decides it. */
export async function budgetVerdict(
  model: string,
  budgets: BudgetSettings | undefined,
  running: readonly RunningSpend[] = [],
  sources: BudgetSources = appSources,
): Promise<BudgetStop | null> {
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
  return { status, providerLabel: instance?.label };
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

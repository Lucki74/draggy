import { describe, expect, it } from "vitest";
import { budgetMessage, budgetShown, checkBudget, periodStart, spendSince, BUDGET_ERROR_PREFIX, NO_LIMITS } from "../stats/budget";
import { translate } from "../i18n";
import { budgetStop, type BudgetSources } from "../stats/budgetGuard";
import { classifyTurnError } from "../agent/turnHistory";
import type { BudgetSettings, MetricRow, ProviderInstance } from "../types";

const at = (month: number, day: number, hour = 12) => new Date(2026, month, day, hour).getTime();
const NOW = at(9, 20);

const row = (extra: Partial<MetricRow> = {}): MetricRow => ({
  recordedAt: at(9, 20, 9),
  workspaceId: "w1",
  chatId: "c1",
  model: "@openai/gpt-4o",
  promptTokens: 1,
  responseTokens: 1,
  responseMs: 1,
  firstTokenMs: 1,
  loadMs: 0,
  taskMs: 1,
  loops: 1,
  tools: {},
  providerId: "openai",
  kind: "billed",
  costMicros: 1_000_000,
  costSource: "table",
  ...extra,
});

const budgets = (extra: Partial<BudgetSettings> = {}): BudgetSettings => ({
  enabled: true,
  global: { dailyMicros: 10_000_000, monthlyMicros: null },
  providers: {},
  ...extra,
});

describe("budget periods", () => {
  it("starts the day and the month at local midnight", () => {
    expect(periodStart(NOW, "daily")).toBe(at(9, 20, 0));
    expect(periodStart(NOW, "monthly")).toBe(at(9, 1, 0));
  });
});

describe("spendSince", () => {
  it("counts only billed rows with a known cost inside the window", () => {
    const rows = [
      row(),
      row({ kind: "account", costMicros: 5_000_000 }),
      row({ kind: "local", costMicros: null }),
      row({ costMicros: null }),
      row({ recordedAt: at(9, 19) }),
    ];
    expect(spendSince(rows, at(9, 20, 0))).toBe(1_000_000);
    expect(spendSince(rows, at(9, 1, 0))).toBe(2_000_000);
  });

  it("narrows to one provider", () => {
    const rows = [row(), row({ providerId: "anthropic", costMicros: 3_000_000 })];
    expect(spendSince(rows, 0, "anthropic")).toBe(3_000_000);
  });
});

describe("checkBudget", () => {
  it("is clear when budgets are off or unset", () => {
    expect(checkBudget([row()], undefined, "openai", NOW).state).toBe("ok");
    expect(checkBudget([row()], budgets({ enabled: false }), "openai", NOW).state).toBe("ok");
    expect(checkBudget([row()], budgets({ global: { dailyMicros: null, monthlyMicros: null } }), "openai", NOW).state).toBe("ok");
  });

  it("warns at 80 percent and blocks at the whole limit", () => {
    expect(checkBudget([row({ costMicros: 7_900_000 })], budgets(), "openai", NOW).state).toBe("ok");
    expect(checkBudget([row({ costMicros: 8_000_000 })], budgets(), "openai", NOW).state).toBe("warn");
    const blocked = checkBudget([row({ costMicros: 10_000_000 })], budgets(), "openai", NOW);
    expect(blocked).toMatchObject({ state: "blocked", scope: "global", period: "daily", spentMicros: 10_000_000, limitMicros: 10_000_000 });
  });

  it("lets a monthly limit block while the day is quiet", () => {
    const setting = budgets({ global: { dailyMicros: null, monthlyMicros: 5_000_000 } });
    const rows = [row({ recordedAt: at(9, 2), costMicros: 5_000_000 })];
    expect(checkBudget(rows, setting, "openai", NOW)).toMatchObject({ state: "blocked", period: "monthly" });
  });

  it("applies a provider limit only to that provider and picks the tightest", () => {
    const setting = budgets({ providers: { anthropic: { dailyMicros: 2_000_000, monthlyMicros: null } } });
    const rows = [row({ providerId: "anthropic", costMicros: 2_000_000 })];
    expect(checkBudget(rows, setting, "anthropic", NOW)).toMatchObject({ state: "blocked", scope: "provider" });
    expect(checkBudget(rows, setting, "openai", NOW).state).toBe("ok");
  });

  it("blocks at once on a limit of zero and ignores a negative one", () => {
    const zero = budgets({ global: { dailyMicros: 0, monthlyMicros: null } });
    expect(checkBudget([], zero, "openai", NOW)).toMatchObject({ state: "blocked", scope: "global", period: "daily", spentMicros: 0, limitMicros: 0, ratio: 1 });
    const negative = budgets({ global: { dailyMicros: -1, monthlyMicros: null } });
    expect(checkBudget([row()], negative, "openai", NOW).state).toBe("ok");
  });
});

describe("the stop message", () => {
  it("reads in English for the model, and its words do not mark a failed reply: the reply carries its kind", () => {
    const status = checkBudget([row({ costMicros: 10_000_000 })], budgets(), "openai", NOW);
    const text = budgetMessage(status, (micros) => `$${micros / 1e6}`);
    expect(text).toBe("Budget reached: $10 of $10 daily limit spent.");
    expect(text.startsWith(BUDGET_ERROR_PREFIX)).toBe(true);
    expect(classifyTurnError(text)).toBe("unknown");
  });

  it("reads in the person's language on the failed reply, with en-US amounts", () => {
    const status = checkBudget([row({ costMicros: 10_000_000 })], budgets(), "openai", NOW);
    expect(budgetShown(status, (key) => translate("fr", key))).toBe("Limite quotidienne atteinte : $10.00 dépensés sur $10.00.");
  });
});

describe("budgetStop", () => {
  const instance = (id: string, kind: ProviderInstance["kind"]) => ({ id, kind, type: id, label: id.toUpperCase() }) as ProviderInstance;
  const sources = (rows: MetricRow[], instances: ProviderInstance[]): BudgetSources => ({
    rows: async () => rows,
    instances: async () => instances,
    now: () => NOW,
  });
  const spent = [row({ costMicros: 10_000_000 })];

  it("stops a billed cloud send once the limit is spent", async () => {
    const text = await budgetStop("@openai/gpt-4o", budgets(), [], sources(spent, [instance("openai", "cloud")]));
    expect(text).toBe("Budget reached: $10.00 of $10.00 daily limit spent.");
  });

  it("never stops a local model or an account login", async () => {
    expect(await budgetStop("llama-3", budgets(), [], sources(spent, []))).toBeNull();
    expect(await budgetStop("@claude/opus", budgets(), [], sources(spent, [instance("claude", "account")]))).toBeNull();
  });

  it("counts what the turn under way has spent, which has no row yet", async () => {
    const cloud = [instance("openai", "cloud")];
    const nine = [row({ costMicros: 9_000_000 })];
    expect(await budgetStop("@openai/gpt-4o", budgets(), [], sources(nine, cloud))).toBeNull();
    expect(await budgetStop("@openai/gpt-4o", budgets(), [{ model: "@openai/gpt-4o", costMicros: 999_999 }], sources(nine, cloud))).toBeNull();
    expect(await budgetStop("@openai/gpt-4o", budgets(), [{ model: "@openai/gpt-4o", costMicros: 1_200_000 }], sources(nine, cloud))).toBe("Budget reached: $10.20 of $10.00 daily limit spent.");
    // A provider cap counts the running turn against the provider it runs on, and no other.
    const capped = budgets({ global: NO_LIMITS, providers: { openai: { dailyMicros: 1_000_000, monthlyMicros: null } } });
    const both = [instance("openai", "cloud"), instance("anthropic", "cloud")];
    expect(await budgetStop("@openai/gpt-4o", capped, [{ model: "@openai/gpt-4o", costMicros: 1_000_000 }], sources([], cloud))).toContain("for OPENAI");
    expect(await budgetStop("@anthropic/claude", capped, [{ model: "@openai/gpt-4o", costMicros: 1_000_000 }], sources([], both))).toBeNull();
    expect(await budgetStop("@openai/gpt-4o", capped, [{ model: "@anthropic/claude", costMicros: 1_000_000 }], sources([], both))).toBeNull();
  });

  it("lets a send through while under the limit or with budgets off", async () => {
    expect(await budgetStop("@openai/gpt-4o", budgets(), [], sources([row()], [instance("openai", "cloud")]))).toBeNull();
    expect(await budgetStop("@openai/gpt-4o", budgets({ enabled: false }), [], sources(spent, [instance("openai", "cloud")]))).toBeNull();
  });
});

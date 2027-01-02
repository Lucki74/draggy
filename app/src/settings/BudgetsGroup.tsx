import { useEffect, useState } from "react";
import { Group, Row, Toggle } from "./Controls";
import { DEFAULT_BUDGETS, NO_LIMITS } from "../stats/budget";
import { swallowed } from "../logger";
import type { AppSettings, BudgetLimits, ProviderInstance } from "../types";

interface BudgetsGroupProps {
  settings: AppSettings;
  onUpdate: (patch: Partial<AppSettings>) => void;
  t: (key: string) => string;
}

const MICROS_PER_DOLLAR = 1_000_000;

/** A dollar amount typed in, kept as micro-dollars. Empty means no limit, and 0 allows nothing. Anything else that is
 * not an amount keeps the limit there was and marks the field. */
function MoneyInput({
  micros,
  label,
  onChange,
}: {
  micros: number | null;
  label: string;
  onChange: (micros: number | null) => void;
}) {
  const [text, setText] = useState(micros === null ? "" : String(micros / MICROS_PER_DOLLAR));
  const [invalid, setInvalid] = useState(false);
  const commit = (input: HTMLInputElement) => {
    const amount = Number(text);
    // A number field reads as empty while it holds other text, and only `badInput` tells the two apart.
    const readable = !input.validity.badInput && Number.isFinite(amount) && amount >= 0;
    setInvalid(!readable);
    if (readable) onChange(text === "" ? null : Math.round(amount * MICROS_PER_DOLLAR));
  };
  return (
    <label
      className={`flex h-8 w-32 items-center gap-1.5 rounded-sm bg-surface-base px-2.5 focus-within:ring-2 focus-within:ring-focus ${invalid ? "shadow-[inset_0_0_0_1px_var(--danger)]" : "shadow-[inset_0_0_0_1px_var(--rule-control)]"}`}
    >
      <span aria-hidden="true" className="text-[0.8125rem] text-text-tertiary">
        $
      </span>
      <input
        type="number"
        min="0"
        step="any"
        inputMode="decimal"
        value={text}
        aria-label={label}
        aria-invalid={invalid}
        onChange={(event) => {
          setText(event.target.value);
          setInvalid(false);
        }}
        onBlur={(event) => commit(event.currentTarget)}
        onKeyDown={(event) => event.key === "Enter" && commit(event.currentTarget)}
        className="min-w-0 flex-1 bg-transparent text-[0.8125rem] tabular-nums text-text-primary outline-none"
      />
    </label>
  );
}

function LimitRows({
  limits,
  title,
  t,
  onChange,
}: {
  limits: BudgetLimits;
  title: string;
  t: (key: string) => string;
  onChange: (limits: BudgetLimits) => void;
}) {
  return (
    <>
      <Row label={`${title}: ${t("budgetDaily")}`}>
        <MoneyInput micros={limits.dailyMicros} label={`${title}: ${t("budgetDaily")}`} onChange={(dailyMicros) => onChange({ ...limits, dailyMicros })} />
      </Row>
      <Row label={`${title}: ${t("budgetMonthly")}`}>
        <MoneyInput micros={limits.monthlyMicros} label={`${title}: ${t("budgetMonthly")}`} onChange={(monthlyMicros) => onChange({ ...limits, monthlyMicros })} />
      </Row>
    </>
  );
}

/** Spending limits: one for everything, and optionally one per paid provider. Reaching one stops new cloud
 * sends until the user presses Retry on the stopped reply. */
export default function BudgetsGroup({ settings, onUpdate, t }: BudgetsGroupProps) {
  const budgets = settings.budgets ?? DEFAULT_BUDGETS;
  const [instances, setInstances] = useState<ProviderInstance[]>([]);

  useEffect(() => {
    let current = true;
    void window.draggy?.providers
      ?.list?.()
      .then((list) => current && setInstances(list.filter((item) => item.kind === "cloud" && item.enabled)))
      .catch(swallowed("settings", "no per-provider limits are offered"));
    return () => {
      current = false;
    };
  }, []);

  const save = (patch: Partial<typeof budgets>) => onUpdate({ budgets: { ...budgets, ...patch } });

  return (
    <Group title={t("budgetTitle")}>
      <Row label={t("budgetEnable")} description={t("budgetEnableHint")}>
        <Toggle checked={budgets.enabled} onChange={(enabled) => save({ enabled })} label={t("budgetEnable")} />
      </Row>
      {budgets.enabled && (
        <>
          <LimitRows title={t("budgetAll")} limits={budgets.global} t={t} onChange={(global) => save({ global })} />
          {instances.map((instance) => (
            <LimitRows
              key={instance.id}
              title={instance.label}
              limits={budgets.providers[instance.id] ?? NO_LIMITS}
              t={t}
              onChange={(limits) => save({ providers: { ...budgets.providers, [instance.id]: limits } })}
            />
          ))}
        </>
      )}
    </Group>
  );
}

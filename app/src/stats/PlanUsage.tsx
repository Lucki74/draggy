import { Button } from "../ui/Button";
import { Icon } from "../ui/icons/Icon";
import { ProviderIcon } from "../providers/ProviderIcon";
import { formatMoney } from "./cost";
import { Pairs, ReadoutTitle } from "./Readout";
import type { ReadoutApi } from "./useReadout";
import { fillText, limitLabel, percent, resetText, type Look } from "./format";
import type { AccountLimit, AccountStatus } from "../types";

/** A signed-in subscription and the limits its vendor reported, or why they are missing. */
export interface PlanState {
  id: string;
  type: string;
  name: string;
  status: AccountStatus | null;
  /** The read is under way, the first time or after Retry. */
  loading: boolean;
}




const spendText = (minor: number, spend: NonNullable<AccountLimit["spend"]>, look: Look) =>
  formatMoney((minor / 10 ** spend.exponent) * 1e6, spend.currency, { locale: look.locale });

function LimitRow({ plan, limit, now, look, readout }: { plan: PlanState; limit: AccountLimit; now: number; look: Look; readout: ReadoutApi }) {
  const used = Math.round(limit.usedPercent);
  const level = used >= 90 ? "full" : used >= 75 ? "warn" : "";
  const key = `plan:${plan.id}:${limit.id}`;
  const hovering = readout.hot?.startsWith("plan:") ?? false;
  const label = limitLabel(limit, look.t);
  const side = limit.spend
    ? fillText(look.t("planSpentOf"), { spent: spendText(limit.spend.usedMinor, limit.spend, look), limit: spendText(limit.spend.limitMinor, limit.spend, look) })
    : limit.resetsAt
      ? resetText(limit.resetsAt, now, look)
      : "";
  const full = limit.resetsAt
    ? new Intl.DateTimeFormat(look.locale, { weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }).format(limit.resetsAt * 1000)
    : null;
  const rows: [string, string][] = [[look.t("planUsed"), percent(limit.usedPercent)]];
  if (limit.spend) {
    rows.push([look.t("costSpent"), spendText(limit.spend.usedMinor, limit.spend, look)]);
    rows.push([look.t("planLimit"), spendText(limit.spend.limitMinor, limit.spend, look)]);
  }
  if (full) rows.push([look.t("planResetsLabel"), full]);
  const content = (
    <>
      <ReadoutTitle>{`${plan.name} · ${label}`}</ReadoutTitle>
      <Pairs rows={rows} />
    </>
  );
  return (
    <div
      data-limit={limit.id}
      className="grid h-8 grid-cols-[88px_minmax(80px,1fr)_44px_132px] items-center gap-x-3 px-4 text-[0.8125rem] tabular-nums"
      onMouseMove={(event) => readout.show(event, key, content)}
      onMouseLeave={readout.hide}
    >
      <span className="whitespace-nowrap text-text-secondary">{label}</span>
      <div
        className="h-2 overflow-hidden rounded-pill bg-surface-raised shadow-[inset_0_0_0_1px_var(--rule)]"
        style={{ opacity: hovering && readout.hot !== key ? 0.35 : 1 }}
      >
        <i
          className={`block h-full rounded-pill ${level === "full" ? "bg-danger" : level === "warn" ? "bg-warn" : "bg-text-secondary"}`}
          style={{ width: `${Math.min(100, Math.max(0, limit.usedPercent))}%` }}
        />
      </div>
      <span className={`text-end font-medium ${level === "full" ? "text-danger" : ""}`}>{percent(limit.usedPercent)}</span>
      <span className="whitespace-nowrap text-end text-text-tertiary">{side}</span>
    </div>
  );
}

/** One block per plan, one meter per limit window the vendor reports, in its own order. */
export default function PlanUsage({
  plans,
  online,
  now,
  look,
  readout,
  onRetry,
}: {
  plans: PlanState[];
  online: boolean;
  now: number;
  look: Look;
  readout: ReadoutApi;
  onRetry: (id: string) => void;
}) {
  return (
    <div className="divide-y divide-rule rounded-md bg-surface-base shadow-[0_0_0_1px_var(--rule-strong)]">
      {plans.map((plan) => {
        const limits = plan.status?.limits ?? [];
        const unread = !online ? look.t("planOffline") : plan.status?.limitsFailed ? look.t("planUnread") : null;
        const tier = plan.status?.plan ? plan.status.plan[0].toUpperCase() + plan.status.plan.slice(1) : null;
        return (
          <section key={plan.id} data-plan={plan.id} className="pb-2">
            <div className="flex items-center gap-2.5 px-4 pb-1 pt-3 text-[0.875rem] leading-5">
              <ProviderIcon type={plan.type} name={plan.name} />
              <span>{plan.name}</span>
              {tier && (
                <span className="ms-0.5 whitespace-nowrap rounded-pill px-1.5 text-[0.6875rem] leading-4 text-text-secondary shadow-[inset_0_0_0_1px_var(--rule-strong)]">
                  {tier}
                </span>
              )}
            </div>
            {unread ? (
              <div className="flex min-h-11 items-center gap-3 px-4 text-[0.8125rem] text-text-secondary">
                {unread}
                <Button
                  variant="secondary"
                  size="dense"
                  className="ms-auto"
                  icon={<Icon name="arrow-clockwise" size={14} className={plan.loading ? "animate-spin" : ""} />}
                  disabled={plan.loading}
                  onClick={() => onRetry(plan.id)}
                >
                  {look.t("retry")}
                </Button>
              </div>
            ) : (
              limits.map((limit) => <LimitRow key={limit.id} plan={plan} limit={limit} now={now} look={look} readout={readout} />)
            )}
          </section>
        );
      })}
    </div>
  );
}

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
  const dim = hovering && readout.hot !== key ? "opacity-35" : "";
  return (
    <div data-limit={limit.id} className="contents" onMouseMove={(event) => readout.show(event, key, content)} onMouseLeave={readout.hide}>
      <span className="flex h-8 items-center whitespace-nowrap text-text-secondary">{label}</span>
      <div className={`h-2 overflow-hidden rounded-pill bg-surface-raised shadow-[inset_0_0_0_1px_var(--rule)] ${dim}`}>
        <i
          className={`block h-full rounded-pill ${level === "full" ? "bg-danger" : level === "warn" ? "bg-warn" : "bg-text-secondary"}`}
          style={{ width: `${Math.min(100, Math.max(0, limit.usedPercent))}%` }}
        />
      </div>
      <span className={`whitespace-nowrap text-end font-medium ${level === "full" ? "text-danger" : ""}`}>{percent(limit.usedPercent)}</span>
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
  // One grid for every plan, so the label and reset columns size to their longest text in any language.
  return (
    <div className="grid grid-cols-[auto_minmax(3rem,1fr)_auto_auto] items-center gap-x-3 rounded-md bg-surface-base px-4 pb-2 text-[0.8125rem] tabular-nums shadow-[0_0_0_1px_var(--rule-strong)]">
      {plans.map((plan, index) => {
        const limits = plan.status?.limits ?? [];
        const unread = !online ? look.t("planOffline") : plan.status?.limitsFailed ? look.t("planUnread") : null;
        const tier = plan.status?.plan ? plan.status.plan[0].toUpperCase() + plan.status.plan.slice(1) : null;
        return (
          <section key={plan.id} data-plan={plan.id} className="contents">
            <div className={`col-span-full -mx-4 flex items-center gap-2.5 px-4 pb-1 pt-3 text-[0.875rem] leading-5 ${index > 0 ? "mt-2 border-t border-rule" : ""}`}>
              <ProviderIcon type={plan.type} name={plan.name} />
              <span>{plan.name}</span>
              {tier && (
                <span className="ms-0.5 whitespace-nowrap rounded-pill px-1.5 text-[0.6875rem] leading-4 text-text-secondary shadow-[inset_0_0_0_1px_var(--rule-strong)]">
                  {tier}
                </span>
              )}
            </div>
            {unread ? (
              <div className="col-span-full flex min-h-11 items-center gap-3 text-text-secondary">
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

import { useCallback, useEffect, useMemo, useState } from "react";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { Icon } from "../ui/icons/Icon";
import { SegmentedControl } from "../ui/SegmentedControl";
import { ProviderIcon } from "../providers/ProviderIcon";
import { logSwallow, swallowed } from "../logger";
import { uiLocale } from "../i18n";
import { formatMoney, type PriceTable } from "./cost";
import { useDisplayMoney } from "./displayMoney";
import { installedBaseModels } from "./baseModelIndex";
import { legacyPricer, localPricer } from "./pricing";
import { orgOf } from "./modelFamily";
import { useReadout, type ReadoutApi } from "./useReadout";
import UsageChart from "./UsageChart";
import PlanUsage, { type PlanState } from "./PlanUsage";
import { chartTitle, duration, fillText, percent, speedText, tokens, type ChartMetric, type Look } from "./format";
import { ModelName, SpeedPairs, Swatch } from "./parts";
import {
  buildStatistics,
  change,
  firstToken,
  periodStart,
  previousSpan,
  priceGroup,
  sumFigures,
  writingSpeed,
  type Figures,
  type ModelLine,
  type Pricers,
  type Statistics,
  type StatsPeriod,
  unbilledMicros,
} from "./statistics";
import type { MetricSummary, ProviderInstance } from "../types";

const PERIODS: { id: StatsPeriod; label: string }[] = [
  { id: "7d", label: "stats7Days" },
  { id: "30d", label: "stats30Days" },
  { id: "12m", label: "stats12Months" },
  { id: "all", label: "statsAllTime" },
];

const EMPTY: MetricSummary = { unit: "day", firstAt: null, recordedSince: null, chats: 0, groups: [] };

const CARD = "rounded-md bg-surface-base shadow-[0_0_0_1px_var(--rule-strong)]";

function Section({ title, side, children }: { title: string; side?: React.ReactNode; children: React.ReactNode }) {
  return (
    <section className="flex flex-col gap-2">
      <div className="flex min-h-7 items-center gap-3">
        <h3 className="me-auto text-[0.8125rem] font-medium leading-5 text-text-secondary">{title}</h3>
        {side}
      </div>
      {children}
    </section>
  );
}

interface Tile {
  label: string;
  value: string;
  note: string | null;
  /** The value carries the tilde of an estimate, explained on hover. */
  estimate?: boolean;
}

function TileView({ tile, look }: { tile: Tile; look: Look }) {
  const { label, value, note, estimate } = tile;
  return (
    <div className="min-w-0 px-4 pb-4 pt-3.5 [&+&]:border-s [&+&]:border-rule">
      <div className="text-[0.8125rem] leading-5 text-text-secondary">{label}</div>
      <div className="text-[1.625rem] font-semibold leading-9 tracking-[-0.01em] tabular-nums" title={estimate ? look.t("statsEstimate") : undefined}>
        {value}
      </div>
      <div className="min-h-4 text-[0.75rem] leading-4 text-text-secondary tabular-nums">{note ?? ""}</div>
    </div>
  );
}

interface Loaded {
  key: string;
  now: number;
  since: number;
  stats: Statistics;
  previous: Figures | null;
}

/** The three headline figures; a selected model shows its share of everything instead of the comparison. */
function tiles(loaded: Loaded, line: ModelLine | null, period: StatsPeriod, look: Look): Tile[] {
  const { stats, previous, now, since } = loaded;
  const all = stats.total;
  const figures = line?.figures ?? all;
  const t = look.t;
  const inOut = fillText(t("statsInOut"), { in: tokens(figures.input), out: tokens(figures.output) });
  const allLocal = all.costMicros === 0 && stats.models.every((model) => model.local);
  const day = new Intl.DateTimeFormat(look.locale, { month: "short", day: "numeric" });
  const vs = (now_: number, before: number | undefined) => {
    const delta = before === undefined ? null : change(now_, before);
    if (delta === null) return null;
    return fillText(period === "7d" ? t("statsVsPrevious7") : t("statsVsPrevious30"), { change: `${delta >= 0 ? "+" : "−"}${Math.abs(delta)}%` });
  };
  const shortData = stats.firstAt !== null && stats.firstAt > since + 24 * 60 * 60 * 1000;
  const startedToday = stats.firstAt !== null && new Date(stats.firstAt).toDateString() === new Date(now).toDateString();
  const months = stats.firstAt === null ? 1 : Math.max(1, Math.round((now - Math.max(since, stats.firstAt)) / (30.44 * 24 * 60 * 60 * 1000)));

  // "Spent" is only money actually billed; with none, the tile shows what the replies would have cost.
  let money: Tile;
  if (figures.billedMicros === 0 && unbilledMicros(figures) > 0) {
    money = { label: t("statsAtCloudPrices"), value: look.money(unbilledMicros(figures), true), note: t("statsNotSpent"), estimate: true };
  } else if (line) {
    money = {
      label: t("costSpent"),
      value: look.money(figures.billedMicros, figures.billedEstimated),
      note: all.billedMicros > 0 ? fillText(t("statsShareOfSpending"), { share: percent((figures.billedMicros / all.billedMicros) * 100) }) : null,
      estimate: figures.billedEstimated,
    };
  } else {
    const note =
      period === "12m" || period === "all"
        ? fillText(t("statsMonthlyAverage"), { amount: look.money(all.billedMicros / months, all.billedEstimated) })
        : startedToday
          ? null
          : shortData && !previous?.replies
            ? fillText(t("statsSince"), { date: day.format(stats.firstAt!) })
            : vs(all.billedMicros, previous?.billedMicros);
    money = { label: t("costSpent"), value: look.money(all.billedMicros, all.billedEstimated), note, estimate: all.billedEstimated };
  }
  const repliesNote = line
    ? fillText(t("statsShareOfReplies"), { share: percent((figures.replies / Math.max(1, all.replies)) * 100) })
    : allLocal
      ? vs(all.replies, previous?.replies)
      : fillText(t("statsInChats"), { count: stats.chats.toLocaleString(look.locale) });
  return [
    money,
    { label: t("statsTokens"), value: tokens(figures.input + figures.output), note: inOut },
    { label: t("statsTurns"), value: figures.replies.toLocaleString(look.locale), note: repliesNote },
  ];
}

function ProviderCell({ line, instances, look }: { line: ModelLine; instances: ProviderInstance[]; look: Look }) {
  if (line.local) {
    return (
      <span className="inline-flex items-center gap-1.5 text-text-secondary">
        <span className="inline-flex h-4 w-4 items-center justify-center rounded-[4px] bg-surface-raised shadow-[inset_0_0_0_1px_var(--rule-strong)]">
          <Icon name="cpu" size={11} />
        </span>
        {look.t("statsLocal")}
      </span>
    );
  }
  const instance = instances.find((item) => item.id === line.providerId);
  const name = instance?.label || instance?.name || line.providerId || "–";
  return (
    <span className="inline-flex items-center gap-1.5 text-text-secondary">
      <ProviderIcon type={instance?.type} name={name} size="w-4 h-4" />
      {name}
    </span>
  );
}

function ModelsTable({ stats, money, selected, onSelect, instances, look }: {
  stats: Statistics;
  money: boolean;
  selected: string | null;
  onSelect: (key: string) => void;
  instances: ProviderInstance[];
  look: Look;
}) {
  const head = "whitespace-nowrap px-2 pb-2 pt-2.5 text-end text-[0.75rem] font-medium text-text-tertiary last:pe-4";
  const cell = "whitespace-nowrap border-t border-rule px-2 py-[9px] text-end last:pe-4";
  return (
    <div className={`${CARD} overflow-x-auto`}>
      <table className="w-full border-collapse text-[0.8125rem] tabular-nums">
        <thead>
          <tr>
            <th className={`${head} w-full max-w-0 ps-4 text-start`}>{look.t("statsModel")}</th>
            <th className={`${head} text-start`}>{look.t("costProvider")}</th>
            <th className={head}>{look.t("statsTurns")}</th>
            <th className={head}>{look.t("costInput")}</th>
            <th className={head}>{look.t("costOutput")}</th>
            {money && <th className={head}>{look.t("statsCost")}</th>}
          </tr>
        </thead>
        <tbody>
          {stats.models.map((line) => {
            const state = selected ? (selected === line.key ? "bg-surface-raised" : "text-text-tertiary") : "";
            return (
              <tr
                key={line.key}
                data-model={line.key}
                aria-selected={selected === line.key}
                className={`cursor-pointer hover:bg-surface-raised ${state}`}
                onClick={() => onSelect(line.key)}
              >
                <td className={`${cell} w-full max-w-0 ps-4 text-start`}>
                  {/* The row's click picks the model; the button gives that to the keyboard and screen readers. */}
                  <button type="button" aria-pressed={selected === line.key} className="flex w-full min-w-0 rounded-xs text-start focus-visible:outline-2 focus-visible:outline-offset-2">
                    <ModelName line={line} />
                  </button>
                </td>
                <td className={`${cell} text-start`}>
                  <ProviderCell line={line} instances={instances} look={look} />
                </td>
                <td className={cell}>{line.figures.replies.toLocaleString(look.locale)}</td>
                <td className={cell}>{tokens(line.figures.input)}</td>
                <td className={cell}>{tokens(line.figures.output)}</td>
                {money && (
                  <td className={cell}>
                    {line.local ? (
                      <span className="text-text-tertiary">–</span>
                    ) : (
                      <span title={line.figures.estimated ? look.t("statsEstimate") : undefined}>{look.money(line.figures.costMicros, line.figures.estimated)}</span>
                    )}
                  </td>
                )}
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

function Speed({ stats, selected, look, readout }: { stats: Statistics; selected: string | null; look: Look; readout: ReadoutApi }) {
  const lines = stats.models.filter((line) => line.figures.responseMs > 0).sort((a, b) => writingSpeed(b.figures) - writingSpeed(a.figures));
  if (lines.length === 0) return null;
  const max = Math.ceil(Math.max(...lines.map((line) => writingSpeed(line.figures))) / 50) * 50 || 1;
  const hovering = readout.hot?.startsWith("speed:") ?? false;
  return (
    <Section title={look.t("statsSpeed")}>
      <div className={CARD}>
        <div className="grid grid-cols-[minmax(96px,auto)_minmax(96px,1fr)_auto_auto] items-center gap-x-3 px-4 pb-3 pt-1 text-[0.8125rem] tabular-nums" onMouseLeave={readout.hide}>
          <div />
          <div />
          <div className="whitespace-nowrap pb-1 pt-1.5 text-end text-[0.75rem] font-medium text-text-tertiary">{look.t("statsWriting")}</div>
          <div className="whitespace-nowrap pb-1 pt-1.5 text-end text-[0.75rem] font-medium text-text-tertiary">{look.t("statsFirstToken")}</div>
          {lines.map((line) => {
            const key = `speed:${line.key}`;
            const dim = (selected && selected !== line.key) || (hovering && readout.hot !== key) ? "opacity-35" : "";
            const first = firstToken(line.figures);
            return (
              <div key={line.key} data-speed={line.key} className="contents" onMouseMove={(event) => readout.show(event, key, <><div className="pb-0.5"><ModelName line={line} badge={14} /></div><SpeedPairs line={line} look={look} /></>)}>
                <div className={`flex h-8 min-w-0 items-center ${dim}`}>
                  <ModelName line={line} />
                </div>
                <div className={`flex h-4 items-center shadow-[inset_1px_0_0_var(--rule-strong)] ${dim}`}>
                  <div className="h-2 rounded-e-[4px]" style={{ width: `${(writingSpeed(line.figures) / max) * 100}%`, background: `var(--series-${line.slot === null ? "other" : line.slot + 1})` }} />
                </div>
                <div className={`min-w-[72px] whitespace-nowrap text-end ${dim}`}>{speedText(writingSpeed(line.figures), look)}</div>
                <div className={`min-w-16 whitespace-nowrap text-end text-text-secondary ${dim}`}>{first === null ? "–" : duration(first, look)}</div>
              </div>
            );
          })}
        </div>
      </div>
    </Section>
  );
}

/** The plans of the signed-in subscription accounts, read from each vendor's own runtime. */
function usePlans() {
  const [plans, setPlans] = useState<PlanState[]>([]);
  const read = useCallback((instance: Pick<ProviderInstance, "id" | "type" | "label" | "name">) => {
    const name = instance.label || instance.name;
    setPlans((list) => {
      const rest = list.filter((plan) => plan.id !== instance.id);
      const old = list.find((plan) => plan.id === instance.id);
      const next = { id: instance.id, type: instance.type, name, status: old?.status ?? null, loading: true };
      return old ? list.map((plan) => (plan.id === instance.id ? next : plan)) : [...rest, next];
    });
    const api = window.draggy?.providers;
    void api
      ?.accountStatus?.(instance.id)
      .then(async (answer) => {
        const status = answer?.success ? answer.status : null;
        // Claude's status comes without the limits, which take a second, slower read.
        if (!status?.signedIn || status.limits !== undefined || status.limitsFailed) return status;
        const limits = await api.accountLimits?.(instance.id);
        return limits?.success ? { ...status, limits: limits.limits, limitsFailed: limits.limitsFailed } : null;
      })
      .catch(swallowed("stats", "plan usage unread: shows the retry", null))
      .then((status) => setPlans((list) => list.map((plan) => (plan.id === instance.id ? { ...plan, status: status ?? { signedIn: true, limitsFailed: true }, loading: false } : plan))));
  }, []);
  return { plans, read };
}

/** The Statistics tab: what the replies cost and used, plan limits, and how fast each model answered. From turns
 * kept on this machine, and clearable. */
export default function StatisticsTab({ t, onNewChat }: { t: (key: string) => string; onNewChat?: () => void }) {
  const api = window.draggy?.metrics;
  const [period, setPeriod] = useState<StatsPeriod>("30d");
  const [metric, setMetric] = useState<ChartMetric>("cost");
  const [selected, setSelected] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const [confirming, setConfirming] = useState(false);
  const [summaries, setSummaries] = useState<{ key: string; now: number; since: number; summary: MetricSummary | null; previous: MetricSummary | null } | null>(null);
  const [prices, setPrices] = useState<{ table: PriceTable | null; instances: ProviderInstance[] } | null>(null);
  const [online, setOnline] = useState(() => navigator.onLine !== false);
  const display = useDisplayMoney();
  const { api: readout, element: readoutElement } = useReadout();
  const { plans, read } = usePlans();
  const key = `${period}:${revision}`;

  const look: Look = useMemo(
    () => ({ t, locale: uiLocale(), money: (micros, estimated = false) => formatMoney(micros, display.currency, { estimated, rate: display.rate, locale: uiLocale() }) }),
    [t, display],
  );

  useEffect(() => {
    if (!api?.summary) return;
    let current = true;
    const now = Date.now();
    const since = periodStart(period, now);
    const before = previousSpan(period, now);
    const ask = (from: number, until: number) =>
      api.summary(from, until).then((answer) => answer?.summary ?? EMPTY).catch((error: unknown) => {
        logSwallow("stats", error, "statistics failed to load: shows empty");
        return EMPTY;
      });
    void Promise.all([ask(since, now), before ? ask(before[0], before[1]) : Promise.resolve(null)]).then(([currentSummary, previous]) => {
      if (current) setSummaries({ key, now, since, summary: currentSummary, previous });
    });
    return () => {
      current = false;
    };
  }, [api, period, key]);

  useEffect(() => {
    let current = true;
    const load = () =>
      Promise.all([
        window.draggy?.pricing?.table().catch(swallowed("stats", "old rows show without an estimate", null)),
        window.draggy?.providers?.list?.().catch(swallowed("stats", "provider names show without pricing", [])),
        installedBaseModels.refresh(),
      ]).then(([answer, instances]) => {
        if (current) setPrices({ table: answer?.success ? (answer.table ?? null) : null, instances: instances ?? [] });
      });
    void load();
    const stop = window.draggy?.pricing?.onUpdated?.(() => void load());
    return () => {
      current = false;
      if (typeof stop === "function") stop();
    };
  }, []);

  const accounts = useMemo(() => (prices?.instances ?? []).filter((instance) => instance.kind === "account" && instance.enabled), [prices]);
  useEffect(() => {
    for (const instance of accounts) read(instance);
  }, [accounts, read]);

  useEffect(() => {
    const update = () => setOnline(navigator.onLine !== false);
    window.addEventListener("online", update);
    window.addEventListener("offline", update);
    return () => {
      window.removeEventListener("online", update);
      window.removeEventListener("offline", update);
    };
  }, []);

  const loaded: Loaded | null = useMemo(() => {
    if (!summaries || summaries.key !== key || !prices || !summaries.summary) return null;
    const pricers: Pricers = { priceLegacy: legacyPricer(prices.table, prices.instances), priceLocal: localPricer(prices.table, installedBaseModels) };
    const stats = buildStatistics(summaries.summary, period, summaries.since, summaries.now, pricers);
    for (const line of stats.models) {
      line.providerType = prices.instances.find((instance) => instance.id === line.providerId)?.type ?? null;
      line.org = line.local && !line.providerId ? orgOf(installedBaseModels.baseModelOf?.(line.key)) : null;
    }
    const previous = summaries.previous ? sumFigures(summaries.previous.groups.map((group) => priceGroup(group, pricers).figures)) : null;
    return { key, now: summaries.now, since: summaries.since, stats, previous };
  }, [summaries, key, prices, period]);

  const clear = async () => {
    setConfirming(false);
    await api?.clear().catch(swallowed("stats", "statistics were not cleared", null));
    setSelected(null);
    setRevision((count) => count + 1);
  };

  if (!api) return null;

  const stats = loaded?.stats;
  const empty = stats !== undefined && stats.recordedSince === null;
  const line = stats?.models.find((model) => model.key === selected) ?? null;
  // A model that left the range, after a period change or a clear, selects nothing.
  const chosen = line?.key ?? null;
  const money = Boolean(stats && stats.total.costMicros > 0);
  const chartMetric: ChartMetric = money ? metric : "tokens";
  const signedIn = plans.filter((plan) => plan.loading || plan.status?.signedIn !== false);
  const shownPlans = signedIn.filter((plan) => plan.status === null || plan.status.limitsFailed || !online || (plan.status.limits?.length ?? 0) > 0);

  return (
    <div className="flex flex-col gap-8 pb-12" onMouseLeave={readout.hide}>
      <header className="flex flex-wrap items-center gap-x-4 gap-y-3">
        <h2 className="me-auto text-[1.375rem] font-semibold leading-8 text-text-primary">{t("statistics")}</h2>
        {!empty && line && (
          <span className="inline-flex h-7 items-center gap-1.5 rounded-pill bg-surface-base pe-1 ps-2.5 text-[0.75rem] shadow-[inset_0_0_0_1px_var(--rule-control)]">
            <Swatch slot={line.slot} />
            <span className="font-mono">{line.name}</span>
            <button type="button" aria-label={t("statsShowAll")} className="flex h-5 w-5 items-center justify-center rounded-pill text-text-secondary hover:bg-surface-raised" onClick={() => setSelected(null)}>
              <Icon name="x" size={12} />
            </button>
          </span>
        )}
        {!empty && (
          <SegmentedControl size="dense" ariaLabel={t("statsRange")} value={period} onChange={setPeriod} options={PERIODS.map((option) => ({ value: option.id, label: t(option.label) }))} />
        )}
      </header>

      {!loaded ? (
        <Icon name="circle-notch" size={20} className="animate-spin text-text-secondary" />
      ) : empty ? (
        <div className={`${CARD} flex flex-col items-center gap-1.5 px-4 py-12 text-center`}>
          <span className="pb-1.5 text-text-tertiary">
            <Icon name="chart-bar" size={32} />
          </span>
          <div className="pb-2.5 text-[0.9375rem] font-medium">{t("statsNoRepliesYet")}</div>
          {onNewChat && (
            <Button size="dense" icon={<Icon name="plus" size={14} />} onClick={onNewChat}>
              {t("newDiscussion")}
            </Button>
          )}
        </div>
      ) : (
        <>
          <div className={`${CARD} grid grid-cols-3`}>
            {tiles(loaded, line, period, look).map((tile) => (
              <TileView key={tile.label} tile={tile} look={look} />
            ))}
          </div>

          {shownPlans.length > 0 && (
            <Section title={t("statsPlans")}>
              <PlanUsage plans={shownPlans} online={online} now={loaded.now} look={look} readout={readout} onRetry={(id) => {
                const instance = accounts.find((item) => item.id === id);
                if (instance) read(instance);
              }} />
            </Section>
          )}

          {stats && stats.models.length > 0 && (
            <>
              <Section
                title={chartTitle(chartMetric, stats.unit, t)}
                side={money && <SegmentedControl size="dense" ariaLabel={t("statsChartMetric")} value={metric} onChange={setMetric} options={[{ value: "cost", label: t("statsCost") }, { value: "tokens", label: t("statsTokens") }]} />}
              >
                <div className={`${CARD} px-4 py-3`}>
                  <UsageChart stats={stats} metric={chartMetric} selected={chosen} look={look} readout={readout} />
                </div>
              </Section>

              <Section title={t("statsModels")}>
                <ModelsTable stats={stats} money={money} selected={chosen} onSelect={(model) => setSelected((now) => (now === model ? null : model))} instances={prices?.instances ?? []} look={look} />
              </Section>

              <Speed stats={stats} selected={chosen} look={look} readout={readout} />
            </>
          )}

          {stats?.recordedSince !== null && stats?.recordedSince !== undefined && (
            <div className={`${CARD} flex min-h-14 items-center gap-6 px-4 py-3`}>
              <div className="min-w-0 flex-1 text-[0.875rem] leading-5">{recordedSince(stats.recordedSince, loaded.now, look)}</div>
              <Button variant="danger" size="dense" icon={<Icon name="trash" size={14} />} onClick={() => setConfirming(true)}>
                {t("statsClear")}
              </Button>
            </div>
          )}
        </>
      )}

      {readoutElement}

      <Dialog
        open={confirming}
        onClose={() => setConfirming(false)}
        title={t("statsConfirmClear")}
        closeLabel={t("closeDialog")}
        actions={
          <>
            <Button variant="secondary" onClick={() => setConfirming(false)}>
              {t("cancel")}
            </Button>
            <Button variant="danger" onClick={() => void clear()}>
              {t("statsClear")}
            </Button>
          </>
        }
      />
    </div>
  );
}

function recordedSince(at: number, now: number, look: Look): string {
  if (new Date(at).toDateString() === new Date(now).toDateString()) {
    return fillText(look.t("statsRecordedSinceToday"), { time: new Intl.DateTimeFormat(look.locale, { hour: "numeric", minute: "2-digit" }).format(at) });
  }
  return fillText(look.t("statsRecordedSince"), { date: new Intl.DateTimeFormat(look.locale, { month: "short", day: "numeric", year: "numeric" }).format(at) });
}


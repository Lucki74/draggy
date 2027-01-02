import { useEffect, useId, useRef, useState } from "react";
import { NUMBER_FIELD, Button, Check, Segmented, Select, Toggle } from "../settings/Controls";
import { fill } from "../onboarding/text";
import { swallowed } from "../logger";
import { Icon } from "../ui/icons/Icon";
import type { HostRule, ProviderInstance, ProviderModel, Routing, RoutingHost, RoutingRules, RoutingSort, ServiceTier } from "../types";
import { Pill } from "./Pill";
import { MODES, NEUTRAL, orderOf, PRECISIONS, rulesFor, sentFor, withMode, withoutModel, withRouting } from "./routing";
import type { Providers } from "./useProviders";

type Translate = (key: string) => string;

const TIERS: ServiceTier[] = ["flex", "standard", "priority", "ultrafast"];
const SORTS: RoutingSort[] = ["automatic", "price", "throughput", "latency", "exacto"];
const HOST_RULES: HostRule[] = ["any", "only", "ignore", "order"];
/** Names a model in the preview while the rules shown are the ones for all of them. */
const SAMPLE_MODEL = "openai/gpt-5.2";

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section aria-label={title} className="flex flex-col gap-2.5">
      <h4 className="text-[0.8125rem] font-semibold text-text-primary">{title}</h4>
      <div className="flex flex-col divide-y divide-rule rounded-[12px] shadow-[inset_0_0_0_1px_var(--rule)]">{children}</div>
    </section>
  );
}

function Line({ label, about, children }: { label: string; about?: string; children: React.ReactNode }) {
  return (
    <div className="flex flex-wrap items-center gap-x-4 gap-y-2 px-3.5 py-2.5">
      <div className="min-w-[10rem] flex-1">
        <p className="text-[0.8125rem] font-medium text-text-primary">{label}</p>
        {about && <p className="mt-0.5 text-xs text-text-secondary">{about}</p>}
      </div>
      {children}
    </div>
  );
}

type LimitKey = "maxPriceIn" | "maxPriceOut" | "minThroughput" | "maxLatency";

/** An optional limit, saved when the field is left or on Enter. Empty means no limit. */
function Limit({
  value,
  label,
  before,
  after,
  allowZero = false,
  onChange,
  t,
}: {
  value: number | undefined;
  label: string;
  before: string;
  after?: string;
  /** A price of zero asks for free hosts; a speed or a delay of zero asks for nothing. */
  allowZero?: boolean;
  onChange: (value: number | undefined) => void;
  t: Translate;
}) {
  const kept = value === undefined ? "" : String(value);
  const [text, setText] = useState(kept);
  const commit = () => {
    const amount = Number(text);
    const valid = text.trim() !== "" && Number.isFinite(amount) && (allowZero ? amount >= 0 : amount > 0);
    if (!valid) setText("");
    const next = valid ? amount : undefined;
    if (next !== value) onChange(next);
  };
  return (
    <label className="flex items-center gap-2 text-xs text-text-secondary">
      {before}
      <input
        type="number"
        min="0"
        step="any"
        inputMode="decimal"
        value={text}
        placeholder={t("routingNoLimit")}
        aria-label={label}
        onChange={(event) => setText(event.target.value)}
        onBlur={commit}
        onKeyDown={(event) => event.key === "Enter" && commit()}
        className={NUMBER_FIELD}
      />
      {after}
    </label>
  );
}

/** The hosts a rule names, and OpenRouter's list to pick them from once it is opened. */
function Hosts({ instance, ordered, chosen, onChange, t }: { instance: ProviderInstance; ordered: boolean; chosen: string[]; onChange: (hosts: string[]) => void; t: Translate }) {
  const [open, setOpen] = useState(false);
  const [hosts, setHosts] = useState<RoutingHost[] | "loading" | "failed" | null>(null);
  const [query, setQuery] = useState("");
  const listId = useId();

  const load = async () => {
    setHosts("loading");
    const answer = await window.draggy?.providers?.hosts(instance.id).catch(swallowed("providers", "the main process already logged this call", null));
    setHosts(answer?.success ? answer.hosts : "failed");
  };
  const toggle = () => {
    if (!open && !Array.isArray(hosts)) void load();
    setOpen(!open);
  };

  const listed = Array.isArray(hosts) ? hosts : [];
  const nameOf = (slug: string) => listed.find((host) => host.slug === slug)?.name ?? slug;
  const needle = query.trim().toLowerCase();
  const shown = listed.filter((host) => host.name.toLowerCase().includes(needle) || host.slug.includes(needle));
  const moveUp = (index: number) => {
    const next = [...chosen];
    [next[index - 1], next[index]] = [next[index], next[index - 1]];
    onChange(next);
  };

  return (
    <div className="flex flex-col gap-2.5 px-3.5 py-2.5">
      {ordered && <p className="text-xs text-text-secondary">{t("routingOrderHint")}</p>}
      <ol className="flex flex-wrap items-center gap-1.5">
        {chosen.map((slug, index) => (
          <li key={slug} className="flex h-7 items-center gap-1 rounded-pill bg-surface-raised pe-1 ps-2.5 text-xs text-text-primary">
            {ordered && <span className="tabular-nums text-text-tertiary">{index + 1}</span>}
            <span dir="ltr">{nameOf(slug)}</span>
            {ordered && index > 0 && (
              <button type="button" aria-label={fill(t("routingMoveUp"), { name: nameOf(slug) })} onClick={() => moveUp(index)} className="rounded-full p-1.5 text-text-secondary hover:text-text-primary">
                <Icon name="arrow-up" size={12} />
              </button>
            )}
            <button
              type="button"
              aria-label={fill(t("routingRemoveHost"), { name: nameOf(slug) })}
              onClick={() => onChange(chosen.filter((host) => host !== slug))}
              className="rounded-full p-1.5 text-text-secondary hover:text-text-primary"
            >
              <Icon name="x" size={12} />
            </button>
          </li>
        ))}
        <li>
          <Button onClick={toggle} expanded={open}>
            {t("routingChooseHosts")}
          </Button>
        </li>
      </ol>
      {open && hosts === "loading" && <p className="text-xs text-text-secondary">{t("loading")}</p>}
      {open && hosts === "failed" && (
        <p role="alert" className="flex items-center gap-2 text-xs text-danger">
          {t("routingHostsFailed")}
          <Button onClick={() => void load()}>{t("retry")}</Button>
        </p>
      )}
      {open && Array.isArray(hosts) && (
        <>
          <label className="flex items-center gap-2 rounded-[10px] bg-surface-base px-3 py-2 text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] focus-within:ring-2 focus-within:ring-focus">
            <Icon name="magnifying-glass" size={14} className="text-text-secondary" />
            <input
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder={t("routingSearchHosts")}
              aria-label={t("routingSearchHosts")}
              aria-controls={listId}
              className="min-w-0 flex-1 bg-transparent text-[0.8125rem] font-medium outline-none"
            />
          </label>
          <ul id={listId} className="grid max-h-56 grid-cols-[repeat(auto-fill,minmax(11rem,1fr))] overflow-y-auto">
            {shown.map((host) => (
              <li key={host.slug}>
                <label className="flex cursor-pointer items-center gap-2.5 rounded-[8px] px-2 py-1.5 text-[0.8125rem] hover:bg-surface-raised/50">
                  <Check
                    checked={chosen.includes(host.slug)}
                    label={host.name}
                    onChange={(on) => onChange(on ? [...chosen, host.slug] : chosen.filter((slug) => slug !== host.slug))}
                  />
                  <span className="truncate" dir="ltr">
                    {host.name}
                  </span>
                </label>
              </li>
            ))}
          </ul>
        </>
      )}
    </div>
  );
}

/** The account's rules, shown as soon as they are changed and saved behind that. */
function useRules(instance: ProviderInstance, providers: Providers): [RoutingRules, (next: RoutingRules) => Promise<void>] {
  const [rules, setRules] = useState<RoutingRules>(instance.routing ?? { defaults: NEUTRAL });
  const stored = useRef(instance.routing);
  const saving = useRef(0);
  useEffect(() => {
    stored.current = instance.routing;
    // While a save is on its way the list may still hold the rules from before the last click.
    if (saving.current === 0) setRules(instance.routing ?? { defaults: NEUTRAL });
  }, [instance.routing]);

  const save = async (next: RoutingRules) => {
    setRules(next);
    saving.current += 1;
    const answer = await providers.update(instance.id, { routing: next });
    saving.current -= 1;
    if (!answer.ok && saving.current === 0) setRules(stored.current ?? { defaults: NEUTRAL });
  };

  return [rules, save];
}

/** How OpenRouter picks a host: one set of rules for the account, and a set of its own for any model that needs one. */
export function RoutingPanel({ instance, models, providers, t }: { instance: ProviderInstance; models: ProviderModel[]; providers: Providers; t: Translate }) {
  const [rules, save] = useRules(instance, providers);
  const [scope, setScope] = useState<string | null>(null);
  const routing = rulesFor(rules, scope);
  const order = orderOf(routing);
  const set = (patch: Partial<Routing>) => void save(withRouting(rules, scope, { ...routing, ...patch }));
  if (instance.routingUnread) {
    return (
      <Section title={t("routing")}>
        <p role="status" className="px-3.5 py-2.5 text-[0.8125rem] text-text-secondary">
          {t("routingUnread")}
        </p>
      </Section>
    );
  }
  const setOrder = (patch: { serviceTier?: ServiceTier; sort?: RoutingSort }) => set({ ...order, ...patch, mode: "custom" });

  // Hundreds of models are listed, so only those in the picker or with rules already are offered.
  const own = Object.keys(rules.models ?? {});
  const named = [...new Set([...models.filter((model) => model.pinned).map((model) => model.id), ...own])];
  const scopes = [
    { id: "", label: t("routingAllModels") },
    ...named.map((id) => ({ id, label: models.find((model) => model.id === id)?.name || id, hint: own.includes(id) ? t("routingOwnRules") : undefined })),
  ];
  const toggle = (key: "allowFallbacks" | "requireParameters" | "zdr" | "allowTraining" | "distillable", label: string, about?: string) => (
    <Line label={label} about={about}>
      <Toggle checked={routing[key]} onChange={(on) => set({ [key]: on })} label={label} />
    </Line>
  );
  // A new value from elsewhere starts the field over.
  const fieldKey = (key: LimitKey) => `${scope ?? ""}:${key}:${routing[key] ?? ""}`;
  const limit = (key: LimitKey) => ({
    value: routing[key],
    onChange: (value: number | undefined) => set({ [key]: value }),
    t,
  });

  return (
    <div className="flex flex-col gap-[22px]">
      <Section title={t("routing")}>
        <Line label={t("routingScope")} about={t("routingScopeAbout")}>
          {scope !== null && own.includes(scope) && <Button onClick={() => void save(withoutModel(rules, scope))}>{t("routingUseDefaults")}</Button>}
          <Select value={scope ?? ""} options={scopes} onChange={(id) => setScope(id || null)} label={t("routingScope")} className="w-full sm:w-64" />
        </Line>
        <Line label={t("routingMode")} about={t("routingModeAbout")}>
          <Segmented value={routing.mode} options={MODES.map((id) => ({ id, label: t(`routingMode_${id}`) }))} onChange={(mode) => set(withMode(routing, mode))} label={t("routingMode")} />
        </Line>
      </Section>

      <Section title={t("routingSpeedAndPrice")}>
        <Line label={t("routingTier")}>
          <Segmented value={order.serviceTier} options={TIERS.map((id) => ({ id, label: t(`routingTier_${id}`) }))} onChange={(serviceTier) => setOrder({ serviceTier })} label={t("routingTier")} />
        </Line>
        <Line label={t("routingSort")}>
          <Select value={order.sort} options={SORTS.map((id) => ({ id, label: t(`routingSort_${id}`) }))} onChange={(sort) => setOrder({ sort: sort as RoutingSort })} label={t("routingSort")} />
        </Line>
        <Line label={t("routingMaxPrice")} about={t("routingMaxPriceAbout")}>
          <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
            <Limit key={fieldKey("maxPriceIn")} {...limit("maxPriceIn")} label={t("routingMaxPriceIn")} before={t("routingIn")} allowZero />
            <Limit key={fieldKey("maxPriceOut")} {...limit("maxPriceOut")} label={t("routingMaxPriceOut")} before={t("routingOut")} allowZero />
          </div>
        </Line>
        <Line label={t("routingTargets")}>
          <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
            <Limit key={fieldKey("minThroughput")} {...limit("minThroughput")} label={t("routingMinSpeed")} before={t("routingAtLeast")} after={t("routingTokensPerSecond")} />
            <Limit key={fieldKey("maxLatency")} {...limit("maxLatency")} label={t("routingMaxDelay")} before={t("routingWithin")} after={t("routingSeconds")} />
          </div>
        </Line>
      </Section>

      <Section title={t("routingHosts")}>
        <Line label={t("routingAllowedHosts")}>
          <Select
            value={routing.hostRule}
            options={HOST_RULES.map((id) => ({ id, label: t(`routingHosts_${id}`) }))}
            onChange={(hostRule) => set({ hostRule: hostRule as HostRule })}
            label={t("routingAllowedHosts")}
          />
        </Line>
        {routing.hostRule !== "any" && (
          <Hosts instance={instance} ordered={routing.hostRule === "order"} chosen={routing.hosts} onChange={(hosts) => set({ hosts })} t={t} />
        )}
        {toggle("allowFallbacks", t("routingFallbacks"))}
        {toggle("requireParameters", t("routingParameters"), t("routingParametersAbout"))}
        <Line label={t("routingPrecision")}>
          <div role="group" aria-label={t("routingPrecision")} className="flex flex-wrap gap-1">
            {PRECISIONS.map((precision) => {
              const on = routing.quantizations.includes(precision);
              return (
                <Pill
                  key={precision}
                  pressed={on}
                  onClick={() => set({ quantizations: on ? routing.quantizations.filter((kept) => kept !== precision) : [...routing.quantizations, precision] })}
                >
                  {precision}
                </Pill>
              );
            })}
          </div>
        </Line>
      </Section>

      <Section title={t("routingPrivacy")}>
        {toggle("zdr", t("routingZdr"))}
        {toggle("allowTraining", t("routingTraining"))}
        {toggle("distillable", t("routingDistillable"))}
      </Section>

      <details className="text-[0.8125rem] text-text-secondary">
        <summary className="cursor-pointer rounded-md outline-none focus-visible:ring-2 focus-visible:ring-focus">{t("routingSent")}</summary>
        <pre dir="ltr" className="mt-2 overflow-x-auto rounded-[12px] bg-surface-raised p-3.5 text-xs text-text-primary">
          {JSON.stringify(sentFor(rules, scope ?? SAMPLE_MODEL), null, 2)}
        </pre>
      </details>
    </div>
  );
}

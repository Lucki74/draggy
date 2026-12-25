import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Icon } from "../ui/icons/Icon";
import { Menu } from "../ui/Menu";
import { Badge, Button, Check, ConfirmDialog, FIELD, Segmented, Toggle } from "../settings/Controls";
import { engineFailure } from "../ai/engineErrors";
import { failureOf } from "../ai/llamaStream";
import { fill } from "../onboarding/text";
import { VENDOR_NAMES } from "./vendors";
import { ProviderIcon } from "./ProviderIcon";
import { RoutingPanel } from "./RoutingPanel";
import { ROUTED_PROVIDER } from "./routing";
import Logo from "../Logo";
import { accountSubtitle, windowLabel } from "./accountSubtitle";
import { formatBytes } from "../formatBytes";
import { forceCapability, installedModelDisplayNames, type InstalledModel } from "../llama";
import { modelVendor } from "./modelVendor";
import type { Providers, ScanState } from "./useProviders";
import type {
  AccountLimit,
  AccountProgress,
  AccountStatus,
  DiscoveredServer,
  ProviderCapability,
  ProviderCatalogEntry,
  ProviderFailure,
  ProviderInstance,
  ProviderModel,
} from "../types";
import { swallowed } from "../logger";
import { composing } from "../ui/shortcuts";
import { useConfirm } from "../settings/useConfirm";
import { ExternalLink } from "../ui/ExternalLink";

type Translate = (key: string) => string;

const CAPABILITIES: { flag: ProviderCapability; label: string }[] = [
  { flag: "tools", label: "capabilityTools" },
  { flag: "vision", label: "capabilityVision" },
  { flag: "thinking", label: "capabilityThinking" },
];
/** The catalog entry a found server with no known signature is named after. */
const GENERIC = "openai-compatible";
/** Servers that can repeat at other addresses under one catalog name, so the user may name each. */
const NAMEABLE = new Set(["custom", GENERIC]);
const LOOPBACK = new Set(["127.0.0.1", "localhost", "[::1]"]);

const hostOf = (baseUrl: string) => {
  try {
    return new URL(baseUrl).host;
  } catch {
    return baseUrl;
  }
};

/** Plain http to anything but this computer: readable by whoever is on the network in between. */
function isUnencrypted(baseUrl: string): boolean {
  try {
    const url = new URL(baseUrl);
    return url.protocol === "http:" && !LOOPBACK.has(url.hostname);
  } catch {
    return false;
  }
}

function Dot({ on }: { on: boolean }) {
  return (
    <span
      aria-hidden
      className={`w-2 h-2 rounded-full flex-shrink-0 ${on ? "bg-text-primary" : "border border-text-tertiary"}`}
    />
  );
}

function RowHead({
  on,
  icon,
  name,
  subtitle,
  children,
}: {
  on: boolean;
  icon: React.ReactNode;
  name: string;
  subtitle: React.ReactNode;
  children?: React.ReactNode;
}) {
  return (
    <div className="flex items-center gap-3 px-4 py-3">
      <Dot on={on} />
      {icon}
      <div className="min-w-0 flex-1">
        <p className="text-sm font-medium truncate">{name}</p>
        <p className="mt-0.5 flex flex-wrap items-center gap-1.5 text-[0.6875rem] font-medium text-text-secondary">{subtitle}</p>
      </div>
      {children}
    </div>
  );
}

/** Where a row stands in the two-pane page: picked or not, and the pane its details go to when picked. */
export type Pane = { selected: boolean; select: () => void; target: HTMLElement | null };

/** How a provider is doing: the dot on its logo, the colour of its note and of its state. */
type Tone = "on" | "off" | "warn" | "found";
const DOTS: Record<Tone, string> = {
  on: "bg-ok",
  off: "bg-surface-base shadow-[inset_0_0_0_1.5px_var(--text-tertiary)]",
  warn: "bg-warn",
  found: "bg-surface-base shadow-[inset_0_0_0_1.5px_var(--warn)]",
};
const NOTES: Record<Tone, string> = { on: "text-text-tertiary", off: "text-text-tertiary", warn: "text-warn", found: "text-warn" };
const STATES: Record<Tone, string> = { on: "text-ok", off: "text-text-secondary", warn: "text-warn", found: "text-warn" };

/** One provider in the list: its logo with a status dot, its name and a short note at the end. */
function ListItem({ pane, icon, name, note, tone }: { pane: Pane; icon: React.ReactNode; name: string; note?: React.ReactNode; tone: Tone }) {
  const id = useId();
  return (
    <button
      type="button"
      onClick={pane.select}
      aria-label={name}
      aria-describedby={note ? id : undefined}
      aria-current={pane.selected || undefined}
      className={`flex w-full items-center gap-2.5 rounded-[10px] p-2 text-start outline-none transition-colors focus-visible:ring-2 focus-visible:ring-focus ${
        pane.selected ? "bg-surface-raised" : "hover:bg-surface-raised/60"
      }`}
    >
      <span className="relative flex h-7 w-7 flex-shrink-0 items-center justify-center rounded-[8px] bg-surface-raised">
        {icon}
        <span aria-hidden className={`absolute -bottom-[3px] -end-[3px] h-2.5 w-2.5 rounded-full ring-2 ring-surface-base ${DOTS[tone]}`} />
      </span>
      <span className={`min-w-0 flex-1 truncate text-[0.8125rem] text-text-primary ${pane.selected ? "font-semibold" : "font-normal"}`}>{name}</span>
      {note && (
        <span id={id} className={`flex flex-shrink-0 items-center gap-1 text-[0.6875rem] ${NOTES[tone]}`}>
          {note}
        </span>
      )}
    </button>
  );
}

/** A picked provider's details, drawn in the page's right pane: its header, what needs doing, its settings, and its actions. */
function Detail({
  pane,
  icon,
  name,
  about,
  state,
  tone,
  head,
  alert,
  footer,
  children,
}: {
  pane: Pane;
  icon: React.ReactNode;
  name: string;
  about: React.ReactNode;
  state?: string;
  tone: Tone;
  head?: React.ReactNode;
  alert?: React.ReactNode;
  footer?: React.ReactNode;
  children?: React.ReactNode;
}) {
  if (!pane.selected || !pane.target) return null;
  return createPortal(
    <section aria-label={name} className="flex flex-col gap-[22px]">
      <div className="flex flex-wrap items-center gap-3.5">
        <span className="flex h-12 w-12 flex-shrink-0 items-center justify-center rounded-[12px] bg-surface-raised">{icon}</span>
        <div className="min-w-[9rem] flex-1">
          <h3 className="truncate text-lg font-semibold leading-6 text-text-primary">{name}</h3>
          <p className="mt-1 flex flex-wrap items-center gap-1.5 text-[0.8125rem] text-text-secondary">{about}</p>
        </div>
        {state && <span className={`flex-shrink-0 rounded-full bg-surface-raised px-2.5 py-[3px] text-xs ${STATES[tone]}`}>{state}</span>}
        {head}
      </div>
      {alert}
      {children}
      {footer && <div className="flex flex-wrap items-center gap-2 border-t border-rule pt-4">{footer}</div>}
    </section>,
    pane.target,
  );
}

/** Something to fix before the provider works, with the one action that fixes it. */
function Alert({ children, action }: { children: React.ReactNode; action?: React.ReactNode }) {
  return (
    <div className="flex flex-wrap items-center gap-3 rounded-[10px] px-3.5 py-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--warn)]">
      <span className="min-w-0 flex-1 break-words">{children}</span>
      {action}
    </div>
  );
}

/** How many cells a usage meter is split into. */
const SEGMENTS = 24;

/** The plan's usage windows as segmented meters, with when each one resets. */
function UsageBars({ limits, t }: { limits: AccountLimit[]; t: Translate }) {
  const shown = limits.filter((limit) => limit.windowMins && !limit.spend);
  if (shown.length === 0) return null;
  return (
    <div className="grid grid-cols-[repeat(auto-fit,minmax(14rem,1fr))] gap-3">
      {shown.map((limit) => {
        const used = Math.min(100, Math.max(0, Math.round(limit.usedPercent)));
        const title = limit.model ? `${windowLabel(limit.windowMins, t)} · ${limit.model}` : (windowLabel(limit.windowMins, t) ?? "");
        const resets = limit.resetsAt ? new Date(limit.resetsAt).toLocaleString(document.documentElement.lang || undefined, { weekday: "short", hour: "numeric", minute: "2-digit" }) : null;
        // Calm while there is room, amber near the cap, red at it.
        const tone = used >= 90 ? "bg-danger" : used >= 70 ? "bg-warn" : "bg-action-bg";
        const text = used >= 90 ? "text-danger" : used >= 70 ? "text-warn" : "text-text-primary";
        const lit = Math.round((used / 100) * SEGMENTS);
        return (
          <div key={limit.id} className="flex flex-col gap-3 rounded-[12px] bg-surface-base/60 p-4 shadow-[inset_0_0_0_1px_var(--rule)]">
            <div className="flex items-baseline justify-between gap-2">
              <span className="text-[0.6875rem] font-semibold uppercase tracking-[0.08em] text-text-tertiary">{title}</span>
              <span className={`text-2xl font-semibold tabular-nums leading-none ${text}`}>
                {used}
                <span className="ms-0.5 text-sm font-medium text-text-tertiary">%</span>
              </span>
            </div>
            <div role="progressbar" aria-label={title} aria-valuenow={used} aria-valuemin={0} aria-valuemax={100} className="flex h-2.5 gap-[3px]">
              {Array.from({ length: SEGMENTS }, (_, index) => (
                <span
                  key={index}
                  className={`flex-1 rounded-[2px] transition-colors duration-500 ${index < lit ? tone : "bg-surface-raised"}`}
                  style={index < lit ? { opacity: 0.55 + (0.45 * (index + 1)) / Math.max(lit, 1) } : undefined}
                />
              ))}
            </div>
            <span className="text-xs text-text-tertiary">{resets ? fill(t("planResets"), { when: resets }) : fill(t("usageUsed"), { percent: String(used) })}</span>
          </div>
        );
      })}
    </div>
  );
}

/** The fullest plan-wide window, for the note beside the plan in the list. */
function usageNote(status: AccountStatus | null): string | null {
  const used = (status?.signedIn ? (status.limits ?? []) : [])
    .filter((limit) => limit.windowMins && !limit.model && !limit.spend)
    .map((limit) => Math.round(limit.usedPercent));
  return used.length ? `${Math.max(...used)}%` : null;
}

/** A label on the left and its control on the right, as the settings rows read. */
function FieldRow({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex flex-wrap items-center gap-3">
      <span className="min-w-[6rem] flex-1 text-[0.8125rem] font-medium text-text-primary">{label}</span>
      {children}
    </div>
  );
}

function Expander({ open, onToggle, label }: { open: boolean; onToggle: () => void; label: string }) {
  return (
    <button
      type="button"
      onClick={onToggle}
      aria-expanded={open}
      aria-label={label}
      className="p-2 rounded-lg text-text-secondary hover:bg-surface-raised transition-colors"
    >
      <Icon name="caret-down" size={16} className={`transition-transform ${open ? "rotate-180" : ""}`} />
    </button>
  );
}

/** The quantization in a GGUF file name, such as "Q8_0" or "IQ4_XS". */
function quantOf(file: string): string | null {
  const hit = /[-_.]((?:I?Q\d(?:_[A-Z0-9]+)*)|BF16|F16|F32)(?:-\d{5}-of-\d{5})?\.gguf$/i.exec(file);
  return hit ? hit[1].toUpperCase() : null;
}

/** Draggy's own engine: the models downloaded to this computer. */
export function EngineRow({ models, pane, t }: { models: InstalledModel[]; pane: Pane; t: Translate }) {
  const name = t("draggyEngine");
  const names = useMemo(() => installedModelDisplayNames(models), [models]);
  return (
    <>
      <ListItem pane={pane} icon={<Logo className="w-4 h-4 flex-shrink-0 text-text-primary" />} name={name} note={String(models.length)} tone="on" />
      <Detail pane={pane} icon={<Logo className="w-7 h-7 flex-shrink-0 text-text-primary" />} name={name} about={t("engineAbout")} state={t("stateRunning")} tone="on">
        <div className="flex flex-col gap-2">
          <div className="flex items-baseline gap-2">
            <span className="flex-1 text-[0.8125rem] font-medium text-text-primary">{t("engineModelsTitle")}</span>
            <span className="text-xs text-text-tertiary">{counted(models.length, t("modelCount_one"), t("modelCount_other"))}</span>
          </div>
          {models.length === 0 ? (
            <p className="text-xs font-medium text-text-secondary">{t("engineNoModels")}</p>
          ) : (
            <ul className="divide-y divide-rule overflow-hidden rounded-[12px] shadow-[0_0_0_1px_var(--rule)]">
              {models.map((model) => (
                <li key={model.name} className="flex items-center gap-3 px-3 py-2.5 text-[0.8125rem]" title={model.name}>
                  <ProviderIcon type={modelVendor(model.name)} name={names.get(model.name) ?? model.name} size="w-4 h-4" />
                  <span className="min-w-0 flex-1 truncate font-medium text-text-primary" dir="ltr">
                    {names.get(model.name) ?? model.name}
                  </span>
                  {model.parameterSize && <span className="text-[0.6875rem] text-text-tertiary">{model.parameterSize}</span>}
                  {quantOf(model.name) && (
                    <span className="rounded-md bg-surface-raised px-1.5 py-0.5 font-mono text-[0.6875rem] text-text-secondary" dir="ltr">
                      {quantOf(model.name)}
                    </span>
                  )}
                  <span className="text-[0.6875rem] text-text-tertiary">{formatBytes(model.size)}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
      </Detail>
    </>
  );
}


/** One count in the scan summary, in the plural form the app's language takes for it. */
function counted(n: number, one: string, other: string): string {
  const form = new Intl.PluralRules(document.documentElement.lang || "en").select(n);
  return fill(form === "one" ? one : other, { n: String(n) });
}

function scanText(state: Exclude<ScanState, { phase: "idle" }>, t: Translate): string {
  switch (state.phase) {
    case "scanning":
      return state.progress
        ? fill(t("scanProgress"), { checked: String(state.progress.checked), total: String(state.progress.total) })
        : t("scanStarting");
    case "done":
      return [
        counted(state.checked, t("scanChecked_one"), t("scanChecked_other")),
        state.found > 0 ? counted(state.found, t("scanFound_one"), t("scanFound_other")) : t("scanNoneFound"),
      ].join(" · ");
    case "failed":
      return t("scanFailed");
  }
}

/** Beside the Scan button: how far the scan has got, what it found, or that it failed. */
export function ScanStatus({ state, t }: { state: ScanState; t: Translate }) {
  if (state.phase === "idle") return null;
  const color = state.phase === "failed" ? "text-danger" : "text-text-tertiary";
  const text = scanText(state, t);
  return (
    <p role="status" title={text} className={`truncate px-1 text-[0.6875rem] font-medium leading-4 ${color}`}>
      {text}
    </p>
  );
}

/** A server found on this computer and not added yet: switching it on adds it. */
export function DiscoveredRow({ server, providers, pane, t }: { server: DiscoveredServer; providers: Providers; pane?: Pane; t: Translate }) {
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const turnOn = async () => {
    setBusy(true);
    // Generic servers share one name, so each is labelled with its port to tell them apart in the model picker.
    const label = server.type === GENERIC ? `${server.name} (:${server.port})` : undefined;
    const added = await providers.add({ type: server.type, label, baseUrl: server.baseUrl });
    setFailed(!added.ok);
    if (added.ok && added.instance) await providers.update(added.instance.id, { enabled: true });
    setBusy(false);
  };
  const toggle = <Toggle checked={false} disabled={busy} onChange={() => void turnOn()} label={server.name} />;
  if (pane) {
    return (
      <>
        <ListItem pane={pane} icon={<ProviderIcon type={server.type} name={server.name} size="w-4 h-4" />} name={server.name} note={t("foundBadge")} tone="found" />
        <Detail
          pane={pane}
          icon={<ProviderIcon type={server.type} name={server.name} size="w-7 h-7" />}
          name={server.name}
          about={fill(t("foundAbout"), { host: hostOf(server.baseUrl) })}
          state={t("stateNotAdded")}
          tone="found"
          alert={
            <Alert
              action={
                <Button tone="primary" disabled={busy} onClick={() => void turnOn()}>
                  {fill(t("useServer"), { name: server.name })}
                </Button>
              }
            >
              {failed ? <span className="text-danger">{t("serverAddFailed")}</span> : fill(t("foundServerHint"), { name: server.name })}
            </Alert>
          }
        />
      </>
    );
  }
  return (
    <div>
      <RowHead on={false} icon={<ProviderIcon type={server.type} name={server.name} />} name={server.name} subtitle={hostOf(server.baseUrl)}>
        {toggle}
      </RowHead>
      {failed && <p className="px-4 pb-3 ps-[68px] text-xs font-medium text-danger">{t("serverAddFailed")}</p>}
    </div>
  );
}

/** A provider the user set up, local or keyed: its switch, and when opened its key, models and more. */
export function InstanceRow({
  instance,
  entry,
  running,
  providers,
  initiallyOpen = false,
  pane,
  t,
}: {
  instance: ProviderInstance;
  entry: ProviderCatalogEntry | undefined;
  /** For a local server: whether the last scan found it. */
  running?: boolean;
  providers: Providers;
  initiallyOpen?: boolean;
  pane?: Pane;
  t: Translate;
}) {
  const [expanded, setOpen] = useState(initiallyOpen);
  const [advanced, setAdvanced] = useState(false);
  const open = pane ? pane.selected : expanded;
  const [models, setModels] = useState<ProviderModel[] | null>(null);
  const [failure, setFailure] = useState<ProviderFailure | null>(null);
  const [message, setMessage] = useState("");

  const listModels = useCallback(
    async (refresh = false) => {
      const answer = await window.draggy?.providers?.models(instance.id, { refresh }).catch(swallowed("providers", "the main process already logged this call", null));
      if (answer?.success) {
        setModels(answer.models);
        setFailure(null);
      } else if (answer) {
        setFailure(answer.error);
      }
    },
    [instance.id],
  );

  // Listed only once there is something to show: a provider switched on, or a row opened.
  useEffect(() => {
    // eslint-disable-next-line react-hooks/set-state-in-effect -- async fetch updates state when models arrive
    if (instance.enabled || open) void listModels();
  }, [instance.enabled, open, instance.hasKey, instance.baseUrl, listModels]);

  const local = instance.kind === "local";
  const blocked = instance.needsKey && (!instance.hasKey || entry?.available === false);
  const pinned = instance.pinnedModels.length;
  const subtitle = [
    local ? hostOf(instance.baseUrl) : instance.hasKey ? `•••• ${instance.keyHint}` : instance.needsKey ? t("noKeyYet") : hostOf(instance.baseUrl),
    local && running === false ? t("serverNotRunning") : models ? fill(t("pinnedOfModels"), { pinned: String(pinned), count: String(models.length) }) : null,
  ].filter(Boolean);

  const saved = (result: { ok: boolean }) => setMessage(result.ok ? "" : t("providerChangeFailed"));
  const subtitleNode = (
    <>
      {subtitle.join(" · ")}
      {instance.newModels?.length > 0 && <Badge>{t("newModelsBadge")}</Badge>}
    </>
  );
  const toggle = (
    <Toggle
      checked={instance.enabled}
      disabled={!instance.enabled && blocked}
      onChange={(enabled) => void providers.update(instance.id, { enabled }).then(saved)}
      label={instance.label}
    />
  );
  const runTest = () => {
    setMessage("");
    void window.draggy?.providers
      ?.test(instance.id)
      .then((answer) => {
        if (answer.success) {
          setMessage(fill(t("testPassed"), { count: String(answer.count) }));
          void listModels();
        } else {
          setMessage(engineFailure(failureOf({ ...answer.error, provider: instance.label })));
        }
      })
      .catch(swallowed("providers", "best effort, the screen works without it"));
  };
  const hasKeyField = instance.needsKey || entry?.id === "custom";
  const failureText = failure && engineFailure(failureOf({ ...failure, provider: instance.label }));
  const nameable = NAMEABLE.has(instance.type);
  const routing = instance.type === ROUTED_PROVIDER && <RoutingPanel instance={instance} models={models ?? []} providers={providers} t={t} />;

  const body = (
    <>
      {nameable && <NameField instance={instance} providers={providers} onSaved={saved} t={t} />}
      {hasKeyField && <KeyField instance={instance} entry={entry} providers={providers} onSaved={saved} t={t} />}
      {hasKeyField && instance.hasKey && <KeyList instance={instance} providers={providers} onSaved={saved} t={t} />}

      <div className="flex flex-wrap items-center gap-2">
        <Button onClick={runTest}>{t("testConnection")}</Button>
        {message && <p className="text-xs font-medium text-text-secondary break-words min-w-0">{message}</p>}
      </div>

      {failureText && !message && <p className="text-xs font-medium text-danger">{failureText}</p>}

      <ModelList instance={instance} models={models} providers={providers} onModels={(change) => setModels((list) => (list ? change(list) : list))} t={t} />

      {routing}

      <Advanced instance={instance} entry={entry} providers={providers} onSaved={saved} t={t} />
    </>
  );

  if (pane) {
    const notRunning = local && running === false;
    const trouble = Boolean(failure) || notRunning || blocked;
    const tone: Tone = instance.enabled ? (trouble ? "warn" : "on") : "off";
    const state = !instance.enabled
      ? t("stateOff")
      : blocked
        ? t("stateNeedsKey")
        : notRunning
          ? t("stateNotRunning")
          : failure
            ? t("stateFailing")
            : t(local ? "stateRunning" : "stateWorking");
    const vendor = (entry?.vendor && VENDOR_NAMES[entry.vendor]) || entry?.name || instance.label;
    const about = local
      ? fill(t("localAbout"), { host: hostOf(instance.baseUrl) })
      : instance.needsKey
        ? fill(t("keyedAbout"), { name: vendor })
        : fill(t("remoteAbout"), { host: hostOf(instance.baseUrl) });
    const alert = blocked ? (
      <Alert>{fill(t("needsKeyAlert"), { name: instance.label })}</Alert>
    ) : notRunning ? (
      <Alert>{fill(t("notRunningAlert"), { name: instance.label })}</Alert>
    ) : failureText && !message ? (
      <Alert
        action={
          <Button tone="primary" onClick={runTest}>
            {t("testAgain")}
          </Button>
        }
      >
        {failureText}
      </Alert>
    ) : null;
    const note = trouble && instance.enabled ? t("noteFix") : models && instance.enabled ? `${pinned}/${models.length}` : null;
    return (
      <>
        <ListItem
          pane={pane}
          icon={<ProviderIcon type={instance.type} name={instance.label} size="w-4 h-4" />}
          name={instance.label}
          note={
            (note || instance.newModels?.length > 0) && (
              <>
                {instance.newModels?.length > 0 && <Badge>{t("newModelsBadge")}</Badge>}
                {note}
              </>
            )
          }
          tone={tone}
        />
        <Detail
          pane={pane}
          icon={<ProviderIcon type={instance.type} name={instance.label} size="w-7 h-7" />}
          name={instance.label}
          about={about}
          state={state}
          tone={tone}
          head={toggle}
          alert={alert}
          footer={
            <>
              <Button onClick={() => setAdvanced((value) => !value)} expanded={advanced}>
                <span className="inline-flex items-center gap-1">
                  {t("advancedSettings")}
                  <Icon name="caret-down" size={12} className={`transition-transform ${advanced ? "rotate-180" : ""}`} />
                </span>
              </Button>
              <Button onClick={runTest}>{t("testConnection")}</Button>
              {message && <p className="min-w-0 break-words text-xs font-medium text-text-secondary">{message}</p>}
              <span className="flex-1" />
              <RemoveProvider instance={instance} providers={providers} t={t} />
            </>
          }
        >
          {nameable && <NameField instance={instance} providers={providers} onSaved={saved} row t={t} />}
          {hasKeyField && <KeyField instance={instance} entry={entry} providers={providers} onSaved={saved} row t={t} />}
          {hasKeyField && instance.hasKey && <KeyList instance={instance} providers={providers} onSaved={saved} t={t} />}
          {!hasKeyField && (
            <FieldRow label={t("providerAddress")}>
              <span className="flex h-8 w-[260px] items-center truncate rounded-[10px] px-3 text-[0.8125rem] text-text-secondary shadow-[inset_0_0_0_1px_var(--rule-control)]" dir="ltr">
                {instance.baseUrl}
              </span>
            </FieldRow>
          )}
          <ModelList instance={instance} models={models} providers={providers} onModels={(change) => setModels((list) => (list ? change(list) : list))} t={t} />
          {routing}
          {advanced && <AdvancedFields instance={instance} entry={entry} providers={providers} onSaved={saved} t={t} />}
        </Detail>
      </>
    );
  }

  return (
    <div>
      <RowHead on={instance.enabled} icon={<ProviderIcon type={instance.type} name={instance.label} />} name={instance.label} subtitle={subtitleNode}>
        {toggle}
        <Expander open={open} onToggle={() => setOpen((value) => !value)} label={instance.label} />
      </RowHead>
      {open && <div className="px-4 pb-4 ps-[68px] flex flex-col gap-4">{body}</div>}
    </div>
  );
}

type SignInStep = { step: "starting" } | AccountProgress;

/** The code Google shows once the page is done: handed to the runtime once, and kept nowhere here. */
function CodeEntry({ id, t }: { id: string; t: Translate }) {
  const [code, setCode] = useState("");
  const [sent, setSent] = useState(false);
  const send = async () => {
    const value = code.trim();
    if (!value) return;
    setCode("");
    setSent(true);
    const answer = await window.draggy?.providers?.accountSubmitCode(id, value).catch(swallowed("providers", "the main process already logged this call", null));
    if (!answer?.success || !answer.accepted) setSent(false);
  };
  if (sent) return null;
  return (
    <>
      <input
        value={code}
        onChange={(event) => setCode(event.target.value)}
        onKeyDown={(event) => event.key === "Enter" && void send()}
        placeholder={t("signInCodePrompt")}
        aria-label={t("signInCodePrompt")}
        className={FIELD}
        spellCheck={false}
        autoComplete="off"
      />
      <Button tone="primary" onClick={() => void send()} disabled={!code.trim()}>
        {t("confirm")}
      </Button>
    </>
  );
}

/** A plan reached through the vendor's own runtime: signed in there, never with a key, and read on open only. */
export function AccountRow({
  entry,
  instance,
  providers,
  register,
  note,
  pane,
  t,
}: {
  entry: ProviderCatalogEntry;
  instance: ProviderInstance | undefined;
  providers: Providers;
  /** Where the Add list finds this row when its plan is picked. */
  register?: (id: string, begin: (() => void) | null) => void;
  /** A line shown above the models once signed in. */
  note?: string;
  pane?: Pane;
  t: Translate;
}) {
  const [status, setStatus] = useState<AccountStatus | null>(null);
  const [signIn, setSignIn] = useState<SignInStep | null>(null);
  const [expanded, setExpanded] = useState(false);
  const open = pane ? pane.selected : expanded;
  // On the two-pane page the row is opened by picking it in the list.
  const setOpen = (value: boolean) => (pane ? value && pane.select() : setExpanded(value));
  const [models, setModels] = useState<ProviderModel[] | null>(null);
  const [message, setMessage] = useState("");
  // Each address the runtime prints asks for a fresh code, even when it repeats the last one.
  const [asks, setAsks] = useState(0);
  // The catalog's size was read at load; a sign-in here has since put the runtime on disk.
  const [fetched, setFetched] = useState(false);
  const id = instance?.id;
  const signedIn = Boolean(status?.signedIn);

  useEffect(() => {
    if (!id) return;
    let live = true;
    void window.draggy?.providers
      ?.accountStatus(id)
      .then((answer) => {
        // A read begun as the row was added can land after its sign-in, and must not undo it.
        if (live && answer.success) setStatus((now) => (now?.signedIn ? now : answer.status));
      })
      .catch(swallowed("providers", "best effort, the screen works without it"));
    return () => {
      live = false;
    };
  }, [id]);

  // Claude's status comes without the limits, which take a second, slower read.
  const needsLimits = signedIn && status?.limits === undefined && !status?.limitsFailed;
  useEffect(() => {
    if (!id || !needsLimits) return;
    let live = true;
    void window.draggy?.providers
      ?.accountLimits?.(id)
      .then((answer) => {
        if (live && answer.success) setStatus((now) => (now?.signedIn ? { ...now, limits: answer.limits, limitsFailed: answer.limitsFailed } : now));
      })
      .catch(swallowed("providers", "best effort, the row shows the plan without its limits"));
    return () => {
      live = false;
    };
  }, [id, needsLimits]);

  useEffect(() => {
    if (!id || !signedIn || !(open || instance?.enabled)) return;
    let live = true;
    void window.draggy?.providers
      ?.models(id)
      .then((answer) => {
        if (live && answer.success) setModels(answer.models);
      })
      .catch(swallowed("providers", "the main process already logged this call"));
    return () => {
      live = false;
    };
  }, [id, signedIn, open, instance?.enabled]);

  const start = async () => {
    const api = window.draggy?.providers;
    setMessage("");
    setSignIn({ step: "starting" });
    let target = instance;
    if (!target) {
      const added = await providers.add({ type: entry.id });
      target = added.ok ? added.instance : undefined;
    }
    if (!api || !target) {
      setSignIn(null);
      setMessage(t("signInFailed"));
      return;
    }
    const targetId = target.id;
    const stop = api.onAccountProgress((progress) => {
      if (progress.id !== targetId) return;
      if (progress.step === "code") setAsks((n) => n + 1);
      setSignIn(progress);
    });
    const answer = await api.accountSignIn(targetId).catch(swallowed("providers", "the main process already logged this call", null));
    stop();
    setSignIn(null);
    if (answer?.success && answer.status.signedIn) {
      setStatus(answer.status);
      // An account has no default models, so the first sign-in ticks what the plan offers.
      const listed = target.pinnedModels.length ? null : await api.models(targetId).catch(swallowed("providers", "the main process already logged this call", null));
      const pinnedModels = listed?.success ? listed.models.map((model) => model.id) : target.pinnedModels;
      await providers.update(targetId, { enabled: true, pinnedModels });
      setOpen(true);
      setFetched(true);
    } else if (answer && !answer.success) {
      setMessage(engineFailure(failureOf({ ...answer.error, provider: entry.name })));
    } else if (!answer?.status.cancelled) {
      setMessage(t("signInFailed"));
    }
  };

  // A plan picked in the Add list opens this row if signed in, or starts its sign-in.
  const begin = () => {
    if (pane) pane.select();
    if (signedIn) setOpen(true);
    else if (!signIn) void start();
  };
  useEffect(() => {
    register?.(entry.id, begin);
    return () => register?.(entry.id, null);
  });

  const signOut = async () => {
    if (!id) return;
    await window.draggy?.providers?.accountSignOut(id).catch(swallowed("providers", "the main process already logged this call", null));
    setStatus({ signedIn: false });
    setModels(null);
    setOpen(false);
    await providers.update(id, { enabled: false });
  };

  const label = instance?.label ?? entry.name;
  const tone: Tone = signedIn && instance?.enabled ? "on" : "off";
  const toggle = instance && signedIn && (
    <Toggle checked={instance.enabled} onChange={(enabled) => void providers.update(instance.id, { enabled })} label={label} />
  );
  const signInBlock = !signedIn && (
    <div className="flex flex-wrap items-center gap-2">
      {signIn ? (
        <>
          <Icon name="circle-notch" size={14} className="animate-spin" />
          {signIn.step === "installing" && (
            <span className="text-xs font-medium text-text-secondary">
              {fill(t("installingRuntime"), { name: entry.name, percent: String(Math.round(signIn.percent)) })}
            </span>
          )}
          {signIn.step === "browser" && <span className="text-xs font-medium text-text-secondary">{t("finishInBrowser")}</span>}
          {signIn.step === "code" && id && <CodeEntry key={asks} id={id} t={t} />}
          {id && <Button onClick={() => void window.draggy?.providers?.accountCancel(id)}>{t("cancel")}</Button>}
          {signIn.step === "installing" && (
            <div
              role="progressbar"
              aria-label={entry.name}
              aria-valuenow={Math.round(signIn.percent)}
              className="basis-full h-2 rounded-full overflow-hidden bg-surface-raised"
            >
              <div
                className="h-full rounded-full transition-all duration-300"
                style={{ width: `${Math.min(100, Math.max(0, signIn.percent))}%`, background: "var(--text-primary)" }}
              />
            </div>
          )}
        </>
      ) : (
        <>
          <Button onClick={() => void start()}>{fill(t("signInWith"), { name: entry.name })}</Button>
          {entry.download && !fetched && (
            <span className="text-xs font-medium text-text-secondary">
              {fill(t("onbSourceDownload"), { size: `${Math.round(entry.download / 1e6)} MB` })}
            </span>
          )}
        </>
      )}
      {message && <p className="text-xs font-medium text-danger break-words min-w-0">{message}</p>}
    </div>
  );
  const body = instance && signedIn && (
    <>
      <div className="flex flex-wrap items-center gap-2">
        {status?.email && <span className="text-xs font-medium text-text-secondary">{fill(t("signedInAs"), { email: status.email })}</span>}
        <Button onClick={() => void signOut()}>{t("signOut")}</Button>
      </div>
      {note && <p className="text-[0.6875rem] font-medium text-text-secondary">{note}</p>}
      <ModelList instance={instance} models={models} providers={providers} onModels={(change) => setModels((list) => (list ? change(list) : list))} t={t} />
    </>
  );

  if (pane) {
    return (
      <>
        <ListItem
          pane={pane}
          icon={<ProviderIcon type={entry.id} name={label} size="w-4 h-4" />}
          name={label}
          note={usageNote(status)}
          tone={tone}
        />
        <Detail
          pane={pane}
          icon={<ProviderIcon type={entry.id} name={label} size="w-7 h-7" />}
          name={label}
          about={
            <>
              {fill(t("planAbout"), { name: entry.name })}
              {signedIn && status?.plan && (
                <>
                  {" "}
                  <span className="text-text-tertiary">
                    <span aria-hidden="true">· </span>
                    <span>{status.plan[0].toUpperCase() + status.plan.slice(1)}</span>
                  </span>
                </>
              )}
            </>
          }
          state={t(signedIn ? "stateSignedIn" : "stateSignedOut")}
          tone={tone}
          head={toggle}
          alert={signInBlock && <Alert action={signInBlock}>{fill(t("signInAlert"), { name: entry.name })}</Alert>}
          footer={
            signedIn && (
              <>
                {status?.email && <span className="text-xs font-medium text-text-secondary">{fill(t("signedInAs"), { email: status.email })}</span>}
                <span className="flex-1" />
                <Button tone="danger" onClick={() => void signOut()}>
                  {t("signOut")}
                </Button>
              </>
            )
          }
        >
          {signedIn && status?.limits && <UsageBars limits={status.limits} t={t} />}
          {note && signedIn && <p className="text-[0.6875rem] font-medium text-text-secondary">{note}</p>}
          {instance && signedIn && <ModelList instance={instance} models={models} providers={providers} onModels={(change) => setModels((list) => (list ? change(list) : list))} t={t} />}
        </Detail>
      </>
    );
  }

  return (
    <div>
      <RowHead on={Boolean(instance?.enabled && signedIn)} icon={<ProviderIcon type={entry.id} name={label} />} name={label} subtitle={accountSubtitle(status, t)}>
        {toggle && (
          <>
            {toggle}
            <Expander open={open} onToggle={() => setExpanded((value) => !value)} label={label} />
          </>
        )}
      </RowHead>
      {signInBlock && <div className="px-4 pb-3 ps-[68px]">{signInBlock}</div>}
      {open && body && <div className="px-4 pb-4 ps-[68px] flex flex-col gap-4">{body}</div>}
    </div>
  );
}

/** The name the provider goes by everywhere, saved when the field is left; a blank one takes the catalog's name back. */
function NameField({
  instance,
  providers,
  onSaved,
  row = false,
  t,
}: {
  instance: ProviderInstance;
  providers: Providers;
  onSaved: (result: { ok: boolean }) => void;
  row?: boolean;
  t: Translate;
}) {
  const [draft, setDraft] = useState(instance.label);
  const [shown, setShown] = useState(instance.label);
  if (shown !== instance.label) {
    setShown(instance.label);
    setDraft(instance.label);
  }
  const save = () => {
    const name = draft.trim();
    if (name === instance.label) {
      setDraft(name);
      return;
    }
    void providers.update(instance.id, { label: name }).then((result) => {
      onSaved(result);
      setDraft(result.ok && result.instance ? result.instance.label : instance.label);
    });
  };
  const input = (
    <input
      value={draft}
      onChange={(event) => setDraft(event.target.value)}
      onBlur={save}
      onKeyDown={(event) => {
        if (composing(event)) return;
        // Enter saves through the blur, so the two never save twice.
        if (event.key === "Enter") event.currentTarget.blur();
        else if (event.key === "Escape" && draft !== instance.label) {
          // Onboarding takes Escape as a step back; here it only undoes an in-progress edit.
          event.stopPropagation();
          setDraft(instance.label);
        }
      }}
      maxLength={80}
      aria-label={`${t("providerName")} ${instance.label}`}
      className={row ? FIELD.replace("sm:w-52", "") : FIELD}
      spellCheck={false}
      autoComplete="off"
    />
  );
  if (row) {
    return (
      <FieldRow label={t("providerName")}>
        <span className="w-[260px] max-w-full">{input}</span>
      </FieldRow>
    );
  }
  return (
    <div className="flex flex-wrap items-center gap-2">
      <span className="text-xs font-medium text-text-secondary w-24 flex-shrink-0">{t("providerName")}</span>
      {input}
    </div>
  );
}

/** Write-only: what is typed goes to the keystore, and only its last four come back. */
function KeyField({
  instance,
  entry,
  providers,
  onSaved,
  row = false,
  t,
}: {
  instance: ProviderInstance;
  entry: ProviderCatalogEntry | undefined;
  providers: Providers;
  onSaved: (result: { ok: boolean }) => void;
  /** Laid out as a settings row: label first, the extras beside it, the field at the end. */
  row?: boolean;
  t: Translate;
}) {
  const [draft, setDraft] = useState("");
  const { ask, dialog } = useConfirm(t);
  const save = () => {
    const key = draft.trim();
    if (!key) return;
    setDraft("");
    void providers.setKey(instance.id, key).then(onSaved);
  };
  const input = (
      <input
        type="password"
        value={draft}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={save}
        onKeyDown={(event) => event.key === "Enter" && save()}
        placeholder={instance.hasKey ? `•••• ${instance.keyHint}` : ""}
        aria-label={`${t("apiKeyLabel")} ${instance.label}`}
        disabled={entry?.available === false}
        className={row ? FIELD.replace("sm:w-52", "") : FIELD}
        spellCheck={false}
        autoComplete="off"
      />
  );
  const extras = (
    <>
      {instance.hasKey && !instance.keys?.length && (
        <Button
          onClick={() =>
            ask({
              title: fill(t("removeKeyTitle"), { name: `${t("apiKeyLabel")} (${instance.label})` }),
              body: t("removeKeyBody"),
              confirmLabel: t("remove"),
              onConfirm: () => void providers.setKey(instance.id, "").then(onSaved),
            })
          }
        >
          {t("remove")}
        </Button>
      )}
      {dialog}
      {entry?.keyUrl && (
        <ExternalLink
          href={entry.keyUrl}
          className="inline-flex items-center gap-1 text-[0.6875rem] font-medium text-text-secondary hover:text-text-primary transition-colors"
        >
          <Icon name="arrow-square-out" size={12} />
          {t("getApiKey")}
        </ExternalLink>
      )}
    </>
  );
  if (row) {
    return (
      <FieldRow label={t("apiKeyLabel")}>
        {extras}
        <span className="w-[260px] max-w-full">{input}</span>
      </FieldRow>
    );
  }
  return (
    <div className="flex flex-wrap items-center gap-2">
      <span className="text-xs font-medium text-text-secondary w-24 flex-shrink-0">{t("apiKeyLabel")}</span>
      {input}
      {extras}
    </div>
  );
}

/** Every stored key of a provider: pick the one requests use, name and add more, delete one. */
function KeyList({
  instance,
  providers,
  onSaved,
  t,
}: {
  instance: ProviderInstance;
  providers: Providers;
  onSaved: (result: { ok: boolean }) => void;
  t: Translate;
}) {
  const [adding, setAdding] = useState(false);
  const [label, setLabel] = useState("");
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const keys = instance.keys ?? [];
  const add = async () => {
    if (!key.trim()) return;
    setBusy(true);
    const result = await providers.addKey(instance.id, label, key);
    setBusy(false);
    onSaved(result);
    if (result.ok) {
      setAdding(false);
      setLabel("");
      setKey("");
    }
  };
  const { ask, dialog } = useConfirm(t);
  const nameOf = (index: number, given: string) => given || fill(t("keyNumbered"), { n: String(index + 1) });
  return (
    <div className="flex flex-col gap-2">
      {dialog}
      {keys.length > 0 && (
        <ul role="radiogroup" aria-label={t("apiKeysLabel")} className="flex flex-col overflow-hidden rounded-[12px] shadow-[inset_0_0_0_1px_var(--rule)]">
          {keys.map((slot, index) => (
            <li key={slot.id} className="flex items-center gap-3 border-t border-rule px-3 py-2 first:border-t-0">
              <button
                type="button"
                role="radio"
                aria-checked={slot.active}
                aria-label={fill(t("useKey"), { name: nameOf(index, slot.label) })}
                onClick={() => !slot.active && void providers.update(instance.id, { activeKey: slot.id }).then(onSaved)}
                className="grid size-4 shrink-0 cursor-pointer place-items-center rounded-full shadow-[inset_0_0_0_1.5px_var(--rule-control)] transition-shadow aria-checked:shadow-[inset_0_0_0_1.5px_var(--action-bg)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
              >
                {slot.active && <span className="size-2 rounded-full bg-action-bg" />}
              </button>
              <span className="min-w-0 flex-1 truncate text-[0.8125rem] font-medium text-text-primary">{nameOf(index, slot.label)}</span>
              <span className="font-mono text-[0.6875rem] text-text-tertiary" dir="ltr">•••• {slot.hint}</span>
              {slot.active && <Badge>{t("keyInUse")}</Badge>}
              <button
                type="button"
                aria-label={fill(t("removeKeyNamed"), { name: nameOf(index, slot.label) })}
                title={t("remove")}
                onClick={() =>
                  ask({
                    title: fill(t("removeKeyTitle"), { name: nameOf(index, slot.label) }),
                    body: t("removeKeyBody"),
                    confirmLabel: t("remove"),
                    onConfirm: () => void providers.removeKey(instance.id, slot.id).then(onSaved),
                  })
                }
                className="grid size-6 cursor-pointer place-items-center rounded-full text-text-tertiary transition-colors hover:bg-surface-raised hover:text-danger focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
              >
                <Icon name="trash" size={13} />
              </button>
            </li>
          ))}
        </ul>
      )}
      {adding ? (
        <div className="flex flex-wrap items-center gap-2">
          <input
            value={label}
            onChange={(event) => setLabel(event.target.value)}
            placeholder={t("keyNamePlaceholder")}
            aria-label={t("keyNamePlaceholder")}
            maxLength={40}
            className={`${FIELD} sm:w-36`}
          />
          <input
            type="password"
            value={key}
            onChange={(event) => setKey(event.target.value)}
            onKeyDown={(event) => event.key === "Enter" && void add()}
            placeholder={t("apiKeyLabel")}
            aria-label={t("newApiKey")}
            className={`${FIELD} min-w-0 flex-1`}
            spellCheck={false}
            autoComplete="off"
          />
          <Button tone="primary" onClick={() => void add()} disabled={busy || !key.trim()}>{t("addKey")}</Button>
          <Button onClick={() => setAdding(false)}>{t("cancel")}</Button>
        </div>
      ) : (
        <button
          type="button"
          onClick={() => setAdding(true)}
          className="inline-flex w-fit cursor-pointer items-center gap-1.5 rounded-full px-2 py-1 text-[0.75rem] font-medium text-text-secondary transition-colors hover:bg-surface-raised hover:text-text-primary"
        >
          <Icon name="plus" size={12} />
          {t("addAnotherKey")}
        </button>
      )}
    </div>
  );
}

/** Ticked models are the only ones the menus offer; each can override what it is said to do. */
function ModelList({
  instance,
  models,
  providers,
  onModels,
  t,
}: {
  instance: ProviderInstance;
  models: ProviderModel[] | null;
  providers: Providers;
  onModels: (change: (list: ProviderModel[]) => ProviderModel[]) => void;
  t: Translate;
}) {
  const [query, setQuery] = useState("");
  // What was last sent, so quick clicks build on each other rather than on a stale instance.
  const saved = useRef({ pinned: instance.pinnedModels, overrides: instance.modelOverrides });
  useEffect(() => {
    saved.current = { pinned: instance.pinnedModels, overrides: instance.modelOverrides };
  }, [instance.pinnedModels, instance.modelOverrides]);
  const shown = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return (models ?? []).filter((model) => !needle || model.id.toLowerCase().includes(needle));
  }, [models, query]);

  if (models === null) return null;
  if (models.length === 0) return <p className="text-xs font-medium text-text-secondary">{t("noModelsListed")}</p>;

  // The list changes at once and the save follows, so a toggle never waits for the provider to list again.
  const pin = (id: string, on: boolean) => {
    const pinned = saved.current.pinned;
    saved.current.pinned = on ? [...pinned.filter((p) => p !== id), id] : pinned.filter((p) => p !== id);
    onModels((list) => list.map((model) => (model.id === id ? { ...model, pinned: on } : model)));
    void providers.update(instance.id, { pinnedModels: saved.current.pinned });
  };
  const override = (model: ProviderModel, flag: ProviderCapability) => {
    const has = model.capabilities.includes(flag);
    const overrides = saved.current.overrides;
    saved.current.overrides = { ...overrides, [model.id]: { ...(overrides[model.id] ?? {}), [flag]: !has } };
    onModels((list) =>
      list.map((item) =>
        item.id === model.id ? { ...item, capabilities: has ? item.capabilities.filter((c) => c !== flag) : [...item.capabilities, flag] } : item,
      ),
    );
    void providers.update(instance.id, { modelOverrides: saved.current.overrides });
    // A "Yes" given in the composer would otherwise keep adding back what was just turned off here.
    if (has && (flag === "tools" || flag === "thinking")) void forceCapability(model.ref, flag, false);
  };

  const on = models.filter((model) => model.pinned).length;
  return (
    <div className="flex flex-col gap-2.5">
      <div className="flex items-baseline gap-2">
        <h4 className="flex-1 text-[0.8125rem] font-semibold text-text-primary">{t("modelsInPicker")}</h4>
        <span className="text-[0.6875rem] text-text-tertiary">{fill(t("modelsOnCount"), { on: String(on), count: String(models.length) })}</span>
      </div>
      {models.length > 8 && (
        <label className="flex items-center gap-2 rounded-[10px] bg-surface-base px-3 py-2 text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] outline-none focus-within:ring-2 focus-within:ring-focus">
          <Icon name="magnifying-glass" size={14} className="text-text-secondary" />
          <input
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder={t("searchModelsPlaceholder")}
            aria-label={t("searchModelsPlaceholder")}
            className="flex-1 min-w-0 bg-transparent text-[0.8125rem] font-medium outline-none"
          />
        </label>
      )}
      <ul className="flex max-h-[26rem] flex-col divide-y divide-rule overflow-y-auto rounded-[12px] shadow-[inset_0_0_0_1px_var(--rule)]">
        {shown.map((model) => {
          const cloud = instance.kind === "local" && model.cloud;
          const abilities = CAPABILITIES.filter(({ flag }) => model.capabilities.includes(flag)).map(({ label }) => t(label));
          return (
            <li key={model.id} className="flex flex-wrap items-center gap-x-3 gap-y-1 px-3 py-2.5 transition-colors hover:bg-surface-raised/50">
              <label className="flex min-w-[8rem] flex-1 cursor-pointer items-center gap-3">
                <Check
                  checked={model.pinned}
                  onChange={(next) => pin(model.id, next)}
                  label={cloud ? `${model.id} ${t("cloudModelBadge")}` : model.id}
                />
                <ProviderIcon type={modelVendor(model.id) ?? (instance.type === "claude" ? "claude" : undefined)} name={model.name || model.id} size="w-4 h-4" />
                <span className="truncate text-[0.8125rem] font-medium" dir="ltr" title={model.name && model.name !== model.id ? model.id : undefined}>
                  {model.name || model.id}
                </span>
                {cloud && <Badge title={t("cloudModelHint")}>{t("cloudModelBadge")}</Badge>}
              </label>
              <Menu
                label={`${t("modelAbilities")} ${model.id}`}
                align="end"
                fitWindow
                items={CAPABILITIES.map(({ flag, label }) => ({
                  id: flag,
                  label: t(label),
                  toggle: true,
                  checked: model.capabilities.includes(flag),
                  onSelect: () => override(model, flag),
                }))}
                trigger={(props) => (
                  <button
                    {...props}
                    type="button"
                    className="inline-flex flex-shrink-0 items-center gap-1 rounded-md px-1.5 py-0.5 text-[0.6875rem] text-text-tertiary transition-colors hover:bg-surface-raised hover:text-text-primary"
                  >
                    {abilities.length ? abilities.join(" · ") : t("modelAbilities")}
                    <Icon name="caret-down" size={10} />
                  </button>
                )}
              />
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/** The address, extra headers and prompt profile, and removing the provider. */
function Advanced({
  instance,
  entry,
  providers,
  onSaved,
  t,
}: {
  instance: ProviderInstance;
  entry: ProviderCatalogEntry | undefined;
  providers: Providers;
  onSaved: (result: { ok: boolean }) => void;
  t: Translate;
}) {
  const [open, setOpen] = useState(false);
  return (
    <div className="flex flex-col gap-3">
      <button
        type="button"
        onClick={() => setOpen((value) => !value)}
        aria-expanded={open}
        className="self-start inline-flex items-center gap-1 text-xs font-medium text-text-secondary hover:text-text-primary"
      >
        {t("advancedSettings")}
        <Icon name="caret-down" size={12} className={`transition-transform ${open ? "rotate-180" : ""}`} />
      </button>
      {open && (
        <>
          <AdvancedFields instance={instance} entry={entry} providers={providers} onSaved={onSaved} t={t} />
          <div>
            <RemoveProvider instance={instance} providers={providers} t={t} />
          </div>
        </>
      )}
    </div>
  );
}

/** The address, extra headers and prompt profile. */
function AdvancedFields({
  instance,
  entry,
  providers,
  onSaved,
  t,
}: {
  instance: ProviderInstance;
  entry: ProviderCatalogEntry | undefined;
  providers: Providers;
  onSaved: (result: { ok: boolean }) => void;
  t: Translate;
}) {
  const [address, setAddress] = useState(instance.baseUrl);
  const headerText = Object.entries(instance.headers ?? {})
    .map(([name, value]) => `${name}: ${value}`)
    .join("\n");
  const [headers, setHeaders] = useState(headerText);

  const saveHeaders = () => {
    if (headers === headerText) return;
    const parsed: Record<string, string> = {};
    for (const line of headers.split("\n")) {
      const colon = line.indexOf(":");
      if (colon > 0) parsed[line.slice(0, colon).trim()] = line.slice(colon + 1).trim();
    }
    void providers.update(instance.id, { headers: parsed }).then(onSaved);
  };

  return (
    <div className="flex flex-col gap-3">
    {entry?.editableBaseUrl && (
      <label className="flex flex-col gap-1">
        <span className="text-xs font-medium text-text-secondary">{t("providerAddress")}</span>
        <input
          value={address}
          onChange={(event) => setAddress(event.target.value)}
          onBlur={() => address !== instance.baseUrl && void providers.update(instance.id, { baseUrl: address }).then(onSaved)}
          dir="ltr"
          className="h-8 w-full rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus"
          spellCheck={false}
        />
        {isUnencrypted(address) && <span className="text-[0.6875rem] font-medium text-danger">{t("unencryptedAddress")}</span>}
      </label>
    )}

    <label className="flex flex-col gap-1">
      <span className="text-xs font-medium text-text-secondary">{t("providerHeaders")}</span>
      <textarea
        value={headers}
        onChange={(event) => setHeaders(event.target.value)}
        onBlur={saveHeaders}
        rows={2}
        dir="ltr"
        placeholder={t("providerHeadersHint")}
        className="w-full resize-y rounded-sm bg-surface-base px-3 py-2 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus"
        spellCheck={false}
      />
    </label>

    <div className="flex flex-col gap-1">
      <span className="text-xs font-medium text-text-secondary">{t("promptProfile")}</span>
      <Segmented
        label={t("promptProfile")}
        value={instance.promptProfile}
        options={[
          { id: "auto", label: t("automatic") },
          { id: "compact", label: t("promptCompact") },
          { id: "full", label: t("promptFull") },
        ]}
        onChange={(promptProfile) => void providers.update(instance.id, { promptProfile }).then(onSaved)}
      />
      <span className="text-[0.6875rem] font-medium text-text-secondary">{t("promptProfileHint")}</span>
    </div>
    </div>
  );
}

/** Removing the provider, behind a confirmation. */
function RemoveProvider({ instance, providers, t }: { instance: ProviderInstance; providers: Providers; t: Translate }) {
  const [confirmingRemove, setConfirmingRemove] = useState(false);
  return (
    <>
    <Button tone="danger" onClick={() => setConfirmingRemove(true)}>
      {t("remove")}
    </Button>
    {confirmingRemove && (
      <ConfirmDialog
        title={fill(t("removeProviderTitle"), { name: instance.label })}
        body={t("removeProviderBody")}
        confirmLabel={t("remove")}
        cancelLabel={t("cancel")}
        onCancel={() => setConfirmingRemove(false)}
        onConfirm={() => {
          setConfirmingRemove(false);
          void providers.remove(instance.id);
        }}
      />
    )}
    </>
  );
}

const untouched = (instance: ProviderInstance | undefined, added: ProviderInstance) =>
  instance !== undefined && !instance.enabled && instance.pinnedModels.length === 0 && instance.baseUrl === added.baseUrl;

/** After an add, a provider with no key to wait for is switched on with the chat models it lists ticked,
 * unless the user switched it, ticked a model or changed its address while the listing was on its way. */
async function switchOnListed(providers: Providers, added: ProviderInstance) {
  if (!untouched(added, added) || (added.needsKey && !added.hasKey)) return;
  const main = window.draggy?.providers;
  const answer = await main?.models(added.id).catch(swallowed("providers", "the main process already logged this call", null));
  const chat = answer?.success ? answer.models.filter((model) => !model.noise).map((model) => model.id) : [];
  if (chat.length === 0) return;
  const kept = await main?.list().catch(swallowed("providers", "the main process already logged this call", null));
  if (untouched(kept?.find((instance) => instance.id === added.id), added)) {
    await providers.update(added.id, { enabled: true, pinnedModels: chat });
  }
}

/** The catalog, searchable; picking one adds it, and one that needs no key is switched on by `switchOnListed`. */
export function AddProvider({
  catalog,
  providers,
  onAdded,
  onPlan,
  startOpen = false,
  onClose,
  t,
}: {
  catalog: ProviderCatalogEntry[];
  providers: Providers;
  onAdded: (id: string) => void;
  /** Shown already open, as the two-pane page does when Add provider is picked. */
  startOpen?: boolean;
  /** Called once the list is done with, so the page can show something else. */
  onClose?: () => void;
  /** Where a plan is signed in to; without one, a vendor with a plan goes straight to its key. */
  onPlan?: (accountId: string) => void;
  t: Translate;
}) {
  const [open, setOpen] = useState(startOpen);
  const [query, setQuery] = useState("");
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState<ProviderCatalogEntry | null>(null);
  const [choosing, setChoosing] = useState<{ key: ProviderCatalogEntry; plan: ProviderCatalogEntry } | null>(null);
  const [addressing, setAddressing] = useState<ProviderCatalogEntry | null>(null);
  const [address, setAddress] = useState("");
  const [name, setName] = useState("");
  const [refused, setRefused] = useState(false);
  const searchRef = useRef<HTMLInputElement>(null);
  const refusalRef = useRef<HTMLParagraphElement>(null);
  // The panel ends the page, so the reason is scrolled to once rather than left below the fold.
  useEffect(() => {
    if (refused) refusalRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [refused]);
  const needle = query.trim().toLowerCase();
  // Accounts are signed in to from their own group, never added with a key. The generic server only names found
  // servers, which have an address; Custom is the way to add one by hand, and it leads the list. A cloud service
  // already added is left out: another account's key goes in that provider's key list.
  const addedTypes = new Set(providers.instances.map((instance) => instance.type));
  const shown = catalog
    .filter(
      (entry) =>
        entry.kind !== "account" &&
        entry.id !== GENERIC &&
        !(entry.kind === "cloud" && entry.id !== "custom" && addedTypes.has(entry.id)) &&
        (!needle || entry.name.toLowerCase().includes(needle)),
    )
    .sort((a, b) => Number(b.id === "custom") - Number(a.id === "custom"));

  const planOf = (entry: ProviderCatalogEntry) =>
    onPlan && entry.vendor ? catalog.find((other) => other.kind === "account" && other.vendor === entry.vendor) : undefined;
  // The registry keeps no custom provider without an address, so it is asked before adding.
  const byKey = (entry: ProviderCatalogEntry) =>
    entry.id === "custom" ? setAddressing(entry) : entry.remote ? setConfirming(entry) : void add(entry);
  const pick = (entry: ProviderCatalogEntry) => {
    const plan = planOf(entry);
    setConfirming(null);
    setAddressing(null);
    setName("");
    setRefused(false);
    if (plan) setChoosing({ key: entry, plan });
    else byKey(entry);
  };
  const close = () => {
    onClose?.();
    setOpen(false);
    setQuery("");
    setChoosing(null);
    setAddressing(null);
    setAddress("");
    setRefused(false);
  };

  const add = async (entry: ProviderCatalogEntry, baseUrl?: string, label?: string) => {
    setBusy(true);
    setRefused(false);
    const added = await providers.add({ type: entry.id, label, baseUrl });
    setBusy(false);
    setConfirming(null);
    if (added.ok && added.instance) {
      close();
      onAdded(added.instance.id);
      void switchOnListed(providers, added.instance);
    } else {
      setRefused(true);
    }
  };
  // Enter reaches this while an add is still on its way, and a second one would add twice.
  const addAddressed = () => !busy && addressing && address.trim() && void add(addressing, address.trim(), name.trim() || undefined);
  const dismiss = () => {
    setAddressing(null);
    setRefused(false);
    searchRef.current?.focus();
  };
  const addressKeys = (event: React.KeyboardEvent<HTMLInputElement>) => {
    if (composing(event)) return;
    if (event.key === "Enter") addAddressed();
    else if (event.key === "Escape") {
      // Onboarding takes Escape as a step back; here it only closes the field.
      event.stopPropagation();
      dismiss();
    }
  };

  if (!open) {
    return (
      <div className="px-4 py-3">
        <Button onClick={() => setOpen(true)}>
          <span className="inline-flex items-center gap-1.5">
            <Icon name="plus" size={14} />
            {t("addProvider")}
          </span>
        </Button>
      </div>
    );
  }

  return (
    <div className="px-4 py-3 flex flex-col gap-2">
      <label className="flex items-center gap-2 rounded-sm bg-surface-base px-3 py-2 text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] outline-none focus-within:ring-2 focus-within:ring-focus">
        <Icon name="magnifying-glass" size={14} className="text-text-secondary" />
        <input
          ref={searchRef}
          autoFocus
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder={t("searchProviders")}
          aria-label={t("searchProviders")}
          className="flex-1 min-w-0 bg-transparent text-sm font-medium outline-none"
        />
        {busy && <Icon name="circle-notch" size={14} className="animate-spin" />}
      </label>
      <ul className="flex flex-col max-h-64 overflow-y-auto">
        {shown.map((entry) => (
          <li key={entry.id}>
            <button
              type="button"
              disabled={busy}
              onClick={() => pick(entry)}
              className="w-full flex items-center gap-2 px-2 py-2 rounded-lg text-start hover:bg-surface-raised transition-colors"
            >
              <ProviderIcon type={entry.id} name={entry.name} />
              <span className="flex-1 min-w-0 truncate text-sm font-medium">{entry.name}</span>
              {entry.kind === "local" && <Badge>{t("onThisComputer")}</Badge>}
            </button>
          </li>
        ))}
      </ul>
      {choosing && (
        <div role="group" aria-label={choosing.key.name} className="flex flex-col gap-1 px-2 py-2">
          {/* Neither way is marked recommended: the lines say what each costs (spec §7.1). */}
          <button
            type="button"
            onClick={() => {
              onPlan?.(choosing.plan.id);
              close();
            }}
            className="w-full flex flex-col items-start px-2 py-2 rounded-lg text-start hover:bg-surface-raised transition-colors"
          >
            <span className="text-sm font-medium">{t("planRoute")}</span>
            <span className="text-[0.6875rem] font-medium text-text-secondary">{t("planRouteBody")}</span>
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              setChoosing(null);
              byKey(choosing.key);
            }}
            className="w-full flex flex-col items-start px-2 py-2 rounded-lg text-start hover:bg-surface-raised transition-colors"
          >
            <span className="text-sm font-medium">{t("keyRoute")}</span>
            <span className="text-[0.6875rem] font-medium text-text-secondary">
              {fill(t("keyRouteBody"), { name: VENDOR_NAMES[choosing.key.vendor ?? "openai"] })}
            </span>
          </button>
        </div>
      )}
      {confirming && (
        <div role="alertdialog" aria-label={confirming.name} className="flex flex-col gap-2 px-2 py-2">
          <p className="text-[0.6875rem] font-medium text-text-secondary">{fill(t("remoteProviderNotice"), { name: confirming.name })}</p>
          <p className="text-xs font-medium font-mono break-all">{confirming.baseUrl}</p>
          <div className="flex gap-2">
            <Button onClick={() => void add(confirming)}>{t("confirm")}</Button>
            <Button onClick={() => setConfirming(null)}>{t("cancel")}</Button>
          </div>
        </div>
      )}
      {addressing && (
        <div role="group" aria-label={addressing.name} className="flex flex-col gap-2 px-2 py-2">
          <label className="flex flex-col gap-1">
            <span className="text-xs font-medium text-text-secondary">{t("providerAddress")}</span>
            <input
              autoFocus
              value={address}
              onChange={(event) => setAddress(event.target.value)}
              onKeyDown={addressKeys}
              dir="ltr"
              className="h-8 w-full rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus"
              spellCheck={false}
              autoComplete="off"
            />
          </label>
          <label className="flex flex-col gap-1">
            <span className="text-xs font-medium text-text-secondary">{t("providerName")}</span>
            <input
              value={name}
              onChange={(event) => setName(event.target.value)}
              onKeyDown={addressKeys}
              maxLength={80}
              placeholder={addressing.name}
              className="h-8 w-full rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus"
              spellCheck={false}
              autoComplete="off"
            />
          </label>
          <div className="flex gap-2">
            <Button onClick={addAddressed} disabled={busy || !address.trim()}>
              {t("confirm")}
            </Button>
            <Button onClick={dismiss}>{t("cancel")}</Button>
          </div>
        </div>
      )}
      {refused && (
        <p ref={refusalRef} className="px-2 text-xs font-medium text-danger break-words">
          {t("providerChangeFailed")}
        </p>
      )}
    </div>
  );
}

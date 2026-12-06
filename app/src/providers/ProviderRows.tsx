import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { Badge, Button, ConfirmDialog, FIELD, Segmented, Toggle } from "../settings/Controls";
import { engineFailure } from "../ai/engineErrors";
import { failureOf } from "../ai/llamaStream";
import { fill } from "../onboarding/text";
import { VENDOR_NAMES } from "./vendors";
import { ProviderIcon } from "./ProviderIcon";
import Logo from "../Logo";
import { accountSubtitle } from "./accountSubtitle";
import type { Providers, ScanState } from "./useProviders";
import type {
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

type Translate = (key: string) => string;

const CAPABILITIES: { flag: ProviderCapability; label: string }[] = [
  { flag: "tools", label: "capabilityTools" },
  { flag: "vision", label: "capabilityVision" },
  { flag: "thinking", label: "capabilityThinking" },
];
/** The catalog entry a found server with no known signature is named after. */
const GENERIC = "openai-compatible";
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

export function EngineRow({ count, t }: { count: number; t: Translate }) {
  return <RowHead on icon={<Logo className="w-5 h-5 flex-shrink-0 text-text-primary" />} name={t("draggyEngine")} subtitle={fill(t("engineSubtitle"), { count: String(count) })} />;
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
  const color = state.phase === "failed" ? "text-danger" : "text-text-secondary";
  return (
    <p role="status" className={`text-xs font-medium ${color}`}>
      {scanText(state, t)}
    </p>
  );
}

/** A server found on this computer and not added yet: switching it on adds it. */
export function DiscoveredRow({ server, providers, t }: { server: DiscoveredServer; providers: Providers; t: Translate }) {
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
  return (
    <div>
      <RowHead on={false} icon={<ProviderIcon type={server.type} name={server.name} />} name={server.name} subtitle={hostOf(server.baseUrl)}>
        <Toggle checked={false} disabled={busy} onChange={() => void turnOn()} label={server.name} />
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
  t,
}: {
  instance: ProviderInstance;
  entry: ProviderCatalogEntry | undefined;
  /** For a local server: whether the last scan found it. */
  running?: boolean;
  providers: Providers;
  initiallyOpen?: boolean;
  t: Translate;
}) {
  const [open, setOpen] = useState(initiallyOpen);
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
  }, [instance.enabled, open, instance.hasKey, instance.baseUrl, instance.modelOverrides, instance.pinnedModels, listModels]);

  const local = instance.kind === "local";
  const blocked = instance.needsKey && (!instance.hasKey || entry?.available === false);
  const pinned = instance.pinnedModels.length;
  const subtitle = [
    local ? hostOf(instance.baseUrl) : instance.hasKey ? `•••• ${instance.keyHint}` : instance.needsKey ? t("noKeyYet") : hostOf(instance.baseUrl),
    local && running === false ? t("serverNotRunning") : models ? fill(t("pinnedOfModels"), { pinned: String(pinned), count: String(models.length) }) : null,
  ].filter(Boolean);

  const saved = (result: { ok: boolean }) => setMessage(result.ok ? "" : t("providerChangeFailed"));

  return (
    <div>
      <RowHead
        on={instance.enabled}
        icon={<ProviderIcon type={instance.type} name={instance.label} />}
        name={instance.label}
        subtitle={
          <>
            {subtitle.join(" · ")}
            {instance.newModels?.length > 0 && <Badge>{t("newModelsBadge")}</Badge>}
          </>
        }
      >
        <Toggle
          checked={instance.enabled}
          disabled={!instance.enabled && blocked}
          onChange={(enabled) => void providers.update(instance.id, { enabled }).then(saved)}
          label={instance.label}
        />
        <Expander open={open} onToggle={() => setOpen((value) => !value)} label={instance.label} />
      </RowHead>

      {open && (
        <div className="px-4 pb-4 ps-[68px] flex flex-col gap-4">
          {(instance.needsKey || entry?.id === "custom") && (
            <KeyField instance={instance} entry={entry} providers={providers} onSaved={saved} t={t} />
          )}

          <div className="flex flex-wrap items-center gap-2">
            <Button
              onClick={() => {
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
              }}
            >
              {t("testConnection")}
            </Button>
            {message && <p className="text-xs font-medium text-text-secondary break-words min-w-0">{message}</p>}
          </div>

          {failure && !message && (
            <p className="text-xs font-medium text-danger">{engineFailure(failureOf({ ...failure, provider: instance.label }))}</p>
          )}

          <ModelList instance={instance} models={models} providers={providers} t={t} />

          <Advanced instance={instance} entry={entry} providers={providers} onSaved={saved} t={t} />
        </div>
      )}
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
  t,
}: {
  entry: ProviderCatalogEntry;
  instance: ProviderInstance | undefined;
  providers: Providers;
  /** Where the Add list finds this row when its plan is picked. */
  register?: (id: string, begin: (() => void) | null) => void;
  /** A line shown above the models once signed in. */
  note?: string;
  t: Translate;
}) {
  const [status, setStatus] = useState<AccountStatus | null>(null);
  const [signIn, setSignIn] = useState<SignInStep | null>(null);
  const [open, setOpen] = useState(false);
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
  }, [id, signedIn, open, instance?.enabled, instance?.modelOverrides]);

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
  const begin = () => (signedIn ? setOpen(true) : !signIn && void start());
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
  return (
    <div>
      <RowHead on={Boolean(instance?.enabled && signedIn)} icon={<ProviderIcon type={entry.id} name={label} />} name={label} subtitle={accountSubtitle(status, t)}>
        {instance && signedIn && (
          <>
            <Toggle checked={instance.enabled} onChange={(enabled) => void providers.update(instance.id, { enabled })} label={label} />
            <Expander open={open} onToggle={() => setOpen((value) => !value)} label={label} />
          </>
        )}
      </RowHead>

      {!signedIn && (
        <div className="px-4 pb-3 ps-[68px] flex flex-wrap items-center gap-2">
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
      )}

      {open && instance && signedIn && (
        <div className="px-4 pb-4 ps-[68px] flex flex-col gap-4">
          <div className="flex flex-wrap items-center gap-2">
            {status?.email && (
              <span className="text-xs font-medium text-text-secondary">{fill(t("signedInAs"), { email: status.email })}</span>
            )}
            <Button onClick={() => void signOut()}>{t("signOut")}</Button>
          </div>
          {note && <p className="text-[0.6875rem] font-medium text-text-secondary">{note}</p>}
          <ModelList instance={instance} models={models} providers={providers} t={t} />
        </div>
      )}
    </div>
  );
}

/** Write-only: what is typed goes to the keystore, and only its last four come back. */
function KeyField({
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
  const [draft, setDraft] = useState("");
  const save = () => {
    const key = draft.trim();
    if (!key) return;
    setDraft("");
    void providers.setKey(instance.id, key).then(onSaved);
  };
  return (
    <div className="flex flex-wrap items-center gap-2">
      <span className="text-xs font-medium text-text-secondary w-24 flex-shrink-0">{t("apiKeyLabel")}</span>
      <input
        type="password"
        value={draft}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={save}
        onKeyDown={(event) => event.key === "Enter" && save()}
        placeholder={instance.hasKey ? `•••• ${instance.keyHint}` : ""}
        aria-label={`${t("apiKeyLabel")} ${instance.label}`}
        disabled={entry?.available === false}
        className={FIELD}
        spellCheck={false}
        autoComplete="off"
      />
      {instance.hasKey && <Button onClick={() => void providers.setKey(instance.id, "").then(onSaved)}>{t("remove")}</Button>}
      {entry?.keyUrl && (
        <a
          href={entry.keyUrl}
          target="_blank"
          rel="noreferrer"
          className="inline-flex items-center gap-1 text-[0.6875rem] font-medium text-text-secondary hover:text-text-primary transition-colors"
        >
          <Icon name="arrow-square-out" size={12} />
          {t("getApiKey")}
        </a>
      )}
    </div>
  );
}

/** Ticked models are the only ones the menus offer; each can override what it is said to do. */
function ModelList({
  instance,
  models,
  providers,
  t,
}: {
  instance: ProviderInstance;
  models: ProviderModel[] | null;
  providers: Providers;
  t: Translate;
}) {
  const [query, setQuery] = useState("");
  const shown = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return (models ?? []).filter((model) => !needle || model.id.toLowerCase().includes(needle));
  }, [models, query]);

  if (models === null) return null;
  if (models.length === 0) return <p className="text-xs font-medium text-text-secondary">{t("noModelsListed")}</p>;

  const pin = (id: string, on: boolean) => {
    const next = on ? [...instance.pinnedModels, id] : instance.pinnedModels.filter((pinned) => pinned !== id);
    void providers.update(instance.id, { pinnedModels: next });
  };
  const override = (model: ProviderModel, flag: ProviderCapability) => {
    const has = model.capabilities.includes(flag);
    const overrides = { ...instance.modelOverrides, [model.id]: { ...(instance.modelOverrides[model.id] ?? {}), [flag]: !has } };
    void providers.update(instance.id, { modelOverrides: overrides });
  };

  return (
    <div className="flex flex-col gap-2">
      <p className="text-xs font-medium text-text-secondary">{t("models")}</p>
      {models.length > 8 && (
        <label className="flex items-center gap-2 rounded-sm bg-surface-base px-3 py-2 text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] outline-none focus-within:ring-2 focus-within:ring-focus">
          <Icon name="magnifying-glass" size={14} className="text-text-secondary" />
          <input
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder={t("searchModelsPlaceholder")}
            aria-label={t("searchModelsPlaceholder")}
            className="flex-1 min-w-0 bg-transparent text-sm font-medium outline-none"
          />
        </label>
      )}
      <ul className="-mx-1 flex flex-col max-h-72 overflow-y-auto px-1">
        {shown.map((model) => {
          const cloud = instance.kind === "local" && model.cloud;
          return (
            <li key={model.id} className="flex flex-wrap items-center gap-2 py-1.5">
              <label className="flex items-center gap-2 min-w-0 flex-1 cursor-pointer">
                <Toggle
                  checked={model.pinned}
                  onChange={(on) => pin(model.id, on)}
                  label={cloud ? `${model.id} ${t("cloudModelBadge")}` : model.id}
                />
                <span className="text-sm font-medium truncate" dir="ltr">
                  {model.id}
                </span>
                {cloud && <Badge title={t("cloudModelHint")}>{t("cloudModelBadge")}</Badge>}
              </label>
              <div className="flex items-center gap-1">
                {CAPABILITIES.map(({ flag, label }) => {
                  const on = model.capabilities.includes(flag);
                  return (
                    <button
                      key={flag}
                      type="button"
                      aria-pressed={on}
                      onClick={() => override(model, flag)}
                      className={`px-2 py-0.5 rounded-md text-[0.625rem] font-medium border transition-colors ${
                        on
                          ? "bg-action-bg text-action-fg border-transparent"
                          : "text-text-secondary border-rule-strong hover:text-text-primary"
                      }`}
                    >
                      {t(label)}
                    </button>
                  );
                })}
              </div>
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
  const [confirmingRemove, setConfirmingRemove] = useState(false);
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

          <div>
            <Button tone="danger" onClick={() => setConfirmingRemove(true)}>
              {t("remove")}
            </Button>
            {confirmingRemove && (
              <ConfirmDialog
                title={fill(t("removeProviderTitle"), { name: instance.name })}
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
          </div>
        </>
      )}
    </div>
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
  t,
}: {
  catalog: ProviderCatalogEntry[];
  providers: Providers;
  onAdded: (id: string) => void;
  /** Where a plan is signed in to; without one, a vendor with a plan goes straight to its key. */
  onPlan?: (accountId: string) => void;
  t: Translate;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState<ProviderCatalogEntry | null>(null);
  const [choosing, setChoosing] = useState<{ key: ProviderCatalogEntry; plan: ProviderCatalogEntry } | null>(null);
  const [addressing, setAddressing] = useState<ProviderCatalogEntry | null>(null);
  const [address, setAddress] = useState("");
  const [refused, setRefused] = useState(false);
  const searchRef = useRef<HTMLInputElement>(null);
  const refusalRef = useRef<HTMLParagraphElement>(null);
  // The panel ends the page, so the reason is scrolled to once rather than left below the fold.
  useEffect(() => {
    if (refused) refusalRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [refused]);
  const needle = query.trim().toLowerCase();
  // Accounts are signed in to from their own group, never added with a key. The generic server only names found
  // servers, which have an address; Custom is the way to add one by hand, and it leads the list.
  const shown = catalog
    .filter(
      (entry) => entry.kind !== "account" && entry.id !== GENERIC && (!needle || entry.name.toLowerCase().includes(needle)),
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
    setRefused(false);
    if (plan) setChoosing({ key: entry, plan });
    else byKey(entry);
  };
  const close = () => {
    setOpen(false);
    setQuery("");
    setChoosing(null);
    setAddressing(null);
    setAddress("");
    setRefused(false);
  };

  const add = async (entry: ProviderCatalogEntry, baseUrl?: string) => {
    setBusy(true);
    setRefused(false);
    const added = await providers.add({ type: entry.id, baseUrl });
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
  const addAddressed = () => !busy && addressing && address.trim() && void add(addressing, address.trim());
  const dismiss = () => {
    setAddressing(null);
    setRefused(false);
    searchRef.current?.focus();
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
              onKeyDown={(event) => {
                // An IME confirms its candidate with Enter; that key is not an add.
                if (event.nativeEvent.isComposing || event.keyCode === 229) return;
                if (event.key === "Enter") addAddressed();
                else if (event.key === "Escape") {
                  // Onboarding takes Escape as a step back; here it only closes the field.
                  event.stopPropagation();
                  dismiss();
                }
              }}
              dir="ltr"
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

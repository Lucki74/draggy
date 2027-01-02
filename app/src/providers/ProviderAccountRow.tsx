import { useEffect, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { Button, FIELD, Toggle } from "../settings/Controls";
import { engineFailure } from "../ai/engineErrors";
import { failureOf } from "../ai/llamaStream";
import { formatBytes } from "../formatBytes";
import { fill } from "../onboarding/text";
import { ProviderIcon } from "./ProviderIcon";
import { accountSubtitle } from "./accountSubtitle";
import type { Providers } from "./useProviders";
import type { AccountProgress, AccountStatus, ProviderCatalogEntry, ProviderInstance, ProviderModel } from "../types";
import { swallowed } from "../logger";
import { ModelList } from "./ProviderFields";
import { type Translate, usageNote } from "./providerFacts";
import { RowHead, type Pane, type Tone, ListItem, Detail, Alert, UsageBars, Expander } from "./providerParts";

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
              {fill(t("onbSourceDownload"), { size: formatBytes(entry.download) })}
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

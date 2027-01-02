import { useCallback, useEffect, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { Badge, Button, Toggle } from "../settings/Controls";
import { engineFailure } from "../ai/engineErrors";
import { failureOf } from "../ai/llamaStream";
import { fill } from "../onboarding/text";
import { VENDOR_NAMES } from "./vendors";
import { ProviderIcon } from "./ProviderIcon";
import { RoutingPanel } from "./RoutingPanel";
import { ROUTED_PROVIDER } from "./routing";
import type { ChangeResult, Providers } from "./useProviders";
import type { ProviderCatalogEntry, ProviderFailure, ProviderInstance, ProviderModel } from "../types";
import { swallowed } from "../logger";
import { BACKEND_ERRORS, backendError } from "../backendErrors";
import { NameField, KeyField, KeyList, ModelList, Advanced, AdvancedFields, RemoveProvider } from "./ProviderFields";
import { type Translate, NAMEABLE, hostOf, listName } from "./providerFacts";
import { RowHead, type Pane, type Tone, ListItem, Detail, Alert, FieldRow, Expander } from "./providerParts";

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

  const pinned = instance.pinnedModels.length;
  const anyPinned = pinned > 0;
  // Listed only once there is something to show: a provider switched on, or a row opened. Again when the first ticks
  // come, since Draggy sets those of a new server itself.
  useEffect(() => {
    // eslint-disable-next-line react-hooks/set-state-in-effect -- async fetch updates state when models arrive
    if (instance.enabled || open) void listModels();
  }, [instance.enabled, open, instance.hasKey, instance.baseUrl, anyPinned, listModels]);

  const local = instance.kind === "local";
  const blocked = instance.needsKey && (!instance.hasKey || entry?.available === false);
  const subtitle = [
    local ? hostOf(instance.baseUrl) : instance.hasKey ? `•••• ${instance.keyHint}` : instance.needsKey ? t("noKeyYet") : hostOf(instance.baseUrl),
    local && running === false ? t("serverNotRunning") : models ? fill(t("pinnedOfModels"), { pinned: String(pinned), count: String(models.length) }) : null,
  ].filter(Boolean);

  const saved = (result: ChangeResult) => {
    const said = result.ok ? undefined : result.error.message;
    const known = said !== undefined && said in BACKEND_ERRORS;
    setMessage(result.ok ? "" : known ? backendError(said) : t("providerChangeFailed"));
  };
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
  // A local server's type never needs a key, but the server itself can: then one is kept, or it refuses without one.
  const localKey = local && (instance.hasKey || failure?.kind === "provider-invalid-key");
  const hasKeyField = instance.needsKey || entry?.id === "custom" || localKey;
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
          name={listName(instance.label, t)}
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
              <RemoveProvider instance={instance} providers={providers} onSaved={saved} t={t} />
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

import { useMemo, useState } from "react";
import { Button, Toggle } from "../settings/Controls";
import { fill } from "../onboarding/text";
import { ProviderIcon } from "./ProviderIcon";
import Logo from "../Logo";
import { formatBytes } from "../formatBytes";
import { installedModelDisplayNames, type InstalledModel } from "../llama";
import { modelVendor } from "./modelVendor";
import type { Providers, ScanState } from "./useProviders";
import type { DiscoveredServer } from "../types";
import { type Translate, GENERIC, hostOf } from "./providerFacts";
import { RowHead, type Pane, ListItem, Detail, Alert } from "./providerParts";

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

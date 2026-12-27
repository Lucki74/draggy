import { useMemo, useState } from "react";
import { Button, FIELD, Toggle } from "../settings/Controls";
import { fill } from "../onboarding/text";
import { ProviderIcon } from "./ProviderIcon";
import Logo from "../Logo";
import { formatBytes } from "../formatBytes";
import { installedModelDisplayNames, type InstalledModel } from "../llama";
import { modelVendor } from "./modelVendor";
import type { Providers, ScanState } from "./useProviders";
import type { DiscoveredServer } from "../types";
import { type Translate, GENERIC, hostOf } from "./providerFacts";
import { composing } from "../ui/shortcuts";
import { RowHead, type Pane, ListItem, Detail, Alert, FieldRow } from "./providerParts";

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

/** What to do about a server the scan did not find: wait for a busy one, or type its address. */
function scanAdvice(state: ScanState, t: Translate): string[] {
  if (state.phase !== "done") return [];
  const ports = state.silent.join(", ");
  return [
    ...(state.silent.length > 0 ? [fill(t(state.silent.length === 1 ? "scanSilent_one" : "scanSilent_other"), { ports })] : []),
    ...(state.found === 0 ? [t("scanTypeAddress")] : []),
  ];
}

/** Beside the Scan button: how far the scan has got, what it found and what else to try, or that it failed. */
export function ScanStatus({ state, t }: { state: ScanState; t: Translate }) {
  if (state.phase === "idle") return null;
  const color = state.phase === "failed" ? "text-danger" : "text-text-tertiary";
  const text = scanText(state, t);
  return (
    <div role="status" className={`min-w-0 px-1 text-[0.6875rem] font-medium leading-4 ${color}`}>
      <p>{text}</p>
      {scanAdvice(state, t).map((advice) => (
        <p key={advice} className="mt-1 text-text-secondary">
          {advice}
        </p>
      ))}
    </div>
  );
}

/** Generic servers share one name, so each is told apart by its port, in the list and in the model picker. */
const UNNAMED = new Set([GENERIC, "custom"]);

/** A server found on this computer and not added yet: only the user adds it, and one that needs a key asks for it. */
export function DiscoveredRow({ server, providers, pane, t }: { server: DiscoveredServer; providers: Providers; pane?: Pane; t: Translate }) {
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const [key, setKey] = useState("");
  const host = hostOf(server.baseUrl);
  const blocked = busy || (server.needsKey && !key.trim());
  const turnOn = async () => {
    if (blocked) return;
    setBusy(true);
    const label = UNNAMED.has(server.type) ? `${server.name} (:${server.port})` : undefined;
    const added = await providers.add({ type: server.type, label, baseUrl: server.baseUrl });
    setFailed(!added.ok);
    if (added.ok && added.instance) {
      const stored = !server.needsKey || (await providers.setKey(added.instance.id, key.trim())).ok;
      if (stored) await providers.update(added.instance.id, { enabled: true });
    }
    setKey("");
    setBusy(false);
  };
  const toggle = <Toggle checked={false} disabled={blocked} onChange={() => void turnOn()} label={server.name} />;
  const advice = [
    fill(t(server.guessed ? "foundGuessHint" : "foundServerHint"), { name: server.name, host }),
    ...(server.needsKey ? [t("foundNeedsKey")] : []),
  ].join(" ");
  const keyInput = server.needsKey && (
    <input
      type="password"
      value={key}
      onChange={(event) => setKey(event.target.value)}
      onKeyDown={(event) => event.key === "Enter" && !composing(event) && void turnOn()}
      aria-label={`${t("apiKeyLabel")} ${server.name}`}
      className={FIELD}
      spellCheck={false}
      autoComplete="off"
    />
  );
  if (pane) {
    // The list is narrow: beside the badge a port number would be cut off.
    const unnamed = UNNAMED.has(server.type);
    return (
      <>
        <ListItem
          pane={pane}
          icon={<ProviderIcon type={server.type} name={server.name} size="w-4 h-4" />}
          name={unnamed ? fill(t("foundPort"), { port: String(server.port) }) : server.name}
          note={unnamed ? undefined : t("foundBadge")}
          tone="found"
        />
        <Detail
          pane={pane}
          icon={<ProviderIcon type={server.type} name={server.name} size="w-7 h-7" />}
          name={server.name}
          about={fill(t("foundAbout"), { host })}
          state={t(server.needsKey ? "stateNeedsKey" : "stateNotAdded")}
          tone="found"
          alert={
            <Alert
              action={
                <Button tone="primary" disabled={blocked} onClick={() => void turnOn()}>
                  {fill(t("useServer"), { name: server.name })}
                </Button>
              }
            >
              {failed ? <span className="text-danger">{t("serverAddFailed")}</span> : advice}
            </Alert>
          }
        >
          {keyInput && <FieldRow label={t("apiKeyLabel")}>{keyInput}</FieldRow>}
        </Detail>
      </>
    );
  }
  return (
    <div>
      <RowHead on={false} icon={<ProviderIcon type={server.type} name={server.name} />} name={server.name} subtitle={server.needsKey ? `${host} · ${t("stateNeedsKey")}` : host}>
        {toggle}
      </RowHead>
      {(server.guessed || server.needsKey) && (
        <div className="flex flex-col gap-2 px-4 pb-3 ps-[68px] text-xs font-medium text-text-secondary">
          <p>{advice}</p>
          {keyInput}
        </div>
      )}
      {failed && <p className="px-4 pb-3 ps-[68px] text-xs font-medium text-danger">{t("serverAddFailed")}</p>}
    </div>
  );
}

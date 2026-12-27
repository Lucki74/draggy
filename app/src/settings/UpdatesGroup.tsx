import { useEffect, useState } from "react";
import { Button, Group, Row, Toggle } from "./Controls";
import { buildLabel, buildNumber, versionLabel } from "../app/buildLabel";
import { formatBytes } from "../formatBytes";
import { swallowed } from "../logger";
import { flushSessionSaves } from "../storage";
import { Icon, type IconName } from "../ui/icons/Icon";
import { ReleaseNotes } from "../updates/ReleaseNotes";
import { putOff, useLaterVersion } from "../updates/offer";
import type { AppSettings, UpdaterState } from "../types";
import { dayText, updatesKind, whenText, type UpdatesKind } from "./updatesState";

type Translate = (key: string) => string;

const REASONS: Record<string, string> = {
  timeout: "updateReasonTimeout",
  unreachable: "updateReasonUnreachable",
  server: "updateReasonServer",
  feed: "updateReasonFeed",
};

const FAILED_TITLES: Record<string, string> = {
  download: "updateDownloadFailed",
  install: "updateInstallFailed",
};

/** A sentence about the last answered check, or nothing before the first one. */
function checkedLine(key: string, state: UpdaterState | null, t: Translate): string {
  return state?.checkedAt ? t(key).replace("{when}", whenText(state.checkedAt, t)) : "";
}

/** In the download step a "server" failure is the file itself, cut short or refused, not the update information. */
function reasonKey(state: UpdaterState | null): string {
  if (state?.failed === "download" && state.reason === "server") return "updateReasonDownload";
  return REASONS[state?.reason ?? ""] ?? "updateReasonOther";
}

function joined(...parts: string[]): string {
  return parts.filter(Boolean).join(" ");
}

/** The status row's icon, title and sentence for each kind. */
function statusText(kind: UpdatesKind, state: UpdaterState | null, t: Translate) {
  switch (kind) {
    case "disabled":
      return { icon: "info", tone: "text-text-tertiary", label: t("updatesDisabled"), description: "" };
    case "checking":
      return {
        icon: "circle-notch",
        tone: "animate-spin text-text-tertiary",
        label: t("updateChecking"),
        description: checkedLine("updateLastChecked", state, t),
      };
    case "current":
      return { icon: "check-circle", tone: "text-ok", label: t("updateCurrent"), description: checkedLine("updateChecked", state, t) };
    case "failed":
      return {
        icon: "warning-circle",
        tone: "text-danger",
        label: t(FAILED_TITLES[state?.failed ?? ""] ?? "updateCheckFailed"),
        description: joined(t(reasonKey(state)), checkedLine("updateLastSuccess", state, t)),
      };
    case "available":
      return { icon: "download-simple", tone: "text-accent-ink", label: availableTitle(state?.version, t), description: availableLine(state, t) };
  }
}

function availableTitle(version: string | null | undefined, t: Translate): string {
  const build = buildNumber(version);
  if (build) return t("updateAvailableBuild").replace("{n}", String(build));
  return t("updateAvailableVersion").replace("{version}", version ?? "");
}

/** "Released today, 190 MB to download. Checked today at 14:32.", or the download's progress. */
function availableLine(state: UpdaterState | null, t: Translate): string {
  if (state?.status === "downloading") return t("updateDownloading").replace("{percent}", String(state.percent));
  if (state?.status === "installing") return t("updateInstalling");
  const released = state?.releasedAt ? t("updateReleased").replace("{day}", dayText(state.releasedAt, t, new Date())) : "";
  const size = state?.size ? t("updateToDownload").replace("{size}", formatBytes(state.size)) : "";
  const facts = [released, size].filter(Boolean).join(", ");
  return joined(facts && `${facts}.`, checkedLine("updateChecked", state, t));
}

/** Versions "v3.0.18 → v3.0.19", the new one in the accent ink. */
function Change({ from, to }: { from: string; to: string }) {
  return (
    <span className="flex items-center gap-1.5">
      <span className="font-normal text-text-tertiary">{from}</span>
      <Icon name="arrow-right" size={12} mirrored className="text-text-tertiary" />
      <span className="text-accent-ink">{to}</span>
    </span>
  );
}

function Value({ children }: { children: React.ReactNode }) {
  return <div className="whitespace-nowrap text-[0.8125rem] font-medium leading-5 tabular-nums text-text-primary">{children}</div>;
}

const RUNNERS: Record<string, string> = { cuda: "CUDA", vulkan: "Vulkan", rocm: "ROCm", metal: "Metal", cpu: "CPU" };
const DEBIAN: Record<string, string> = { trixie: "13", forky: "14" };

export interface EngineInfo {
  tag: string | null;
  runner: string | null;
}

export interface UpdatesViewProps {
  state: UpdaterState | null;
  version: string | null;
  engine: EngineInfo | null;
  image: { name: string; suite: string } | null;
  autoUpdate: boolean;
  mainUpdates: boolean;
  t: Translate;
  onAutoUpdate: (on: boolean) => void;
  onMainUpdates: (on: boolean) => void;
  onCheck: () => void;
  onInstall: () => void;
  onInstallEngine?: () => void;
}

/** The section itself, on plain values, so every state can be drawn without the main process. */
export function UpdatesView({
  state,
  version,
  engine,
  image,
  autoUpdate,
  mainUpdates,
  t,
  onAutoUpdate,
  onMainUpdates,
  onCheck,
  onInstall,
  onInstallEngine,
}: UpdatesViewProps) {
  const later = useLaterVersion();
  const kind = updatesKind(state);
  const status = statusText(kind, state, t);
  const next = kind === "available" ? (state?.version ?? null) : null;
  const offered = state?.status === "available";
  const folded = offered && later === next;

  let actions: React.ReactNode;
  if (kind === "available") {
    actions = (
      <div className="flex items-center gap-2">
        {offered && !folded && <Button onClick={() => putOff(next)}>{t("updateLater")}</Button>}
        <Button tone="primary" onClick={onInstall} disabled={!offered}>
          {t("updateInstallRestart")}
        </Button>
      </div>
    );
  } else if (kind === "failed") {
    actions = <Button onClick={onCheck}>{t("updateTryAgain")}</Button>;
  } else {
    actions = (
      <Button onClick={onCheck} disabled={kind !== "current"}>
        {t("checkUpdatesButton")}
      </Button>
    );
  }

  return (
    <>
      <Group title={t("settingsUpdates")}>
        <div>
          <Row
            label={status.label}
            description={status.description || undefined}
            icon={<Icon name={status.icon as IconName} size={20} className={status.tone} />}
          >
            {actions}
          </Row>
          {kind === "available" && !folded && state?.notes && (
            <div className="ps-8 pb-4">
              <ReleaseNotes notes={state.notes} t={t} />
            </div>
          )}
        </div>
        {state?.engine && (
          <Row
            label={t("updateEngineAvailable").replace("{tag}", state.engine)}
            description={
              state.engineFailed
                ? `${t("updateInstallFailed")}. ${t("updateReasonOther")}`
                : state.engineBusy
                  ? t("updateEngineBusy")
                  : undefined
            }
            icon={
              state.engineFailed ? (
                <Icon name="warning-circle" size={20} className="text-danger" />
              ) : (
                <Icon name="download-simple" size={20} className="text-accent-ink" />
              )
            }
          >
            {onInstallEngine && (
              <Button tone="primary" onClick={onInstallEngine} disabled={Boolean(state.engineInstalling)}>
                {state.engineInstalling ? t("updateEngineInstalling") : t("updateEngineInstall")}
              </Button>
            )}
          </Row>
        )}
        <Row label={t("updateChannel")}>
          <Value>{t(mainUpdates ? "updateChannelMain" : "updateChannelReleases")}</Value>
        </Row>
        <Row label={t("updateFromMain")} description={t("updateFromMainHint")}>
          <Toggle checked={mainUpdates} onChange={onMainUpdates} label={t("updateFromMain")} />
        </Row>
        <Row label={t("updateAutoAtStartup")}>
          <Toggle checked={autoUpdate} onChange={onAutoUpdate} label={t("updateAutoAtStartup")} />
        </Row>
      </Group>
      <Group title={t("updateVersions")}>
        <Row label="Draggy">
          <Value>
            {version && next ? <Change from={`v${version}`} to={`v${next}`} /> : versionLabel(version, t) || "…"}
          </Value>
        </Row>
        <Row label={t("updateCore")}>
          <Value>{version && next ? <Change from={buildLabel(version, t)} to={buildLabel(next, t)} /> : buildLabel(version, t) || "…"}</Value>
        </Row>
        {engine && (
          <Row
            label={t("updateLocalEngine")}
            description={engine.runner && RUNNERS[engine.runner] ? t("updateEngineBuild").replace("{runner}", RUNNERS[engine.runner]) : undefined}
          >
            <Value>{engine.tag && state?.engine ? <Change from={engine.tag} to={state.engine} /> : (engine.tag ?? t("updateNotInstalled"))}</Value>
          </Row>
        )}
        {image && (
          <Row label={t("updateSandboxImage")} description={DEBIAN[image.suite] ? `Debian ${DEBIAN[image.suite]}` : undefined}>
            <Value>{image.name}</Value>
          </Row>
        )}
      </Group>
    </>
  );
}

const logged = () => swallowed("settings", "the main process already logged this call");

/** The last section of General: a newer Draggy, how updates arrive and the version of each part. */
export function UpdatesGroup({ settings, onUpdate, t }: { settings: AppSettings; onUpdate: (patch: Partial<AppSettings>) => void; t: Translate }) {
  const [version, setVersion] = useState<string | null>(null);
  const [state, setState] = useState<UpdaterState | null>(null);
  const [engine, setEngine] = useState<EngineInfo | null>(null);
  const [image, setImage] = useState<{ name: string; suite: string } | null>(null);

  useEffect(() => {
    const api = window.draggy;
    api?.appInfo().then((info) => setVersion(info.version)).catch(logged());
    api?.sandbox?.image().then(setImage).catch(logged());
    const updater = api?.updater;
    if (!updater) return;
    updater
      .state()
      .then((current) => {
        setState(current);
        // Nothing has been asked since launch, so the section asks rather than show an old answer. The user did not
        // ask, so the engine keeps its own pace.
        if (current.status === "idle") updater.check({ auto: true }).then(setState).catch(logged());
      })
      .catch(logged());
    return updater.onState(setState);
  }, []);

  useEffect(() => {
    const api = window.draggy;
    if (!api?.gguf?.status) return;
    if (state?.engineInstalling) return;
    api.gguf
      .status()
      .then((status) => setEngine({ tag: status.engineBuild ?? null, runner: status.hasBinary ? (status.runnerType ?? null) : null }))
      .catch(logged());
  }, [state?.engine, state?.engineInstalling, state?.engineInstalled]);

  const updater = window.draggy?.updater;
  return (
    <UpdatesView
      state={state}
      version={version}
      engine={engine}
      image={image}
      autoUpdate={settings.autoUpdate !== false}
      t={t}
      mainUpdates={settings.mainUpdates === true}
      onAutoUpdate={(autoUpdate) => onUpdate({ autoUpdate })}
      onMainUpdates={(mainUpdates) => {
        onUpdate({ mainUpdates });
        // Asks the new channel at once; the check names it, since the settings save may not have landed yet.
        updater?.check({ main: mainUpdates }).then(setState).catch(logged());
      }}
      onCheck={() => updater?.check().then(setState).catch(logged())}
      onInstall={() =>
        // The restart skips the quit save, so a reply written in the last moments would be lost.
        void flushSessionSaves()
          .catch(swallowed("updates", "the install goes ahead with what is already saved"))
          .then(() => updater?.install().then(setState).catch(logged()))
      }
      onInstallEngine={() => updater?.installEngine?.().then(setState).catch(logged())}
    />
  );
}

import { useEffect, useState } from "react";
import {
  cancelSandboxDownload,
  chooseSandboxTier,
  ensureSandbox,
  ownSandbox,
  refreshSandbox,
  removeSandbox,
  SANDBOX_BUSY,
  retryBoot,
  sandboxTiers,
  setUpSandbox,
  switchSandboxTier,
  tierInstead,
  useSandbox,
  type SandboxState,
} from "../app/sandbox";
import { formatBytes, formatTransferred } from "../formatBytes";
import { swallowed } from "../logger";
import { fill } from "../onboarding/text";
import { Icon, type IconName } from "../ui/icons/Icon";
import { ProgressLine } from "../ui/ProgressLine";
import type { AppSettings, SandboxStorage, SandboxTierInfo } from "../types";
import { Block, Button, ConfirmDialog, Group, Page, Row, Toggle } from "./Controls";
import SandboxBackendRows from "./SandboxBackendRows";
import SandboxSetUpDialog from "./SandboxSetUpDialog";
import SandboxTierRow from "./SandboxTierRow";
import { UNAVAILABLE, asSentence, sandboxFailureText } from "./sandboxFailure";
import { sandboxTierName } from "./sandboxTierText";

type Translate = (key: string) => string;

interface SandboxPageProps {
  settings: AppSettings;
  onUpdate: (patch: Partial<AppSettings>) => void;
  t: Translate;
}

/** The command sandbox, for Chat and Code alike: how it is, its tools, its network, its disk space, and where else
 * commands can run. */
export default function SandboxPage({ settings, onUpdate, t }: SandboxPageProps) {
  const sandbox = useSandbox();
  const own = ownSandbox(sandbox.status).state;
  useEffect(() => {
    void refreshSandbox(false, true);
  }, []);
  const canExist = own !== "loading" && own !== "macos" && own !== "unavailable";
  return (
    <Page title={t("sandboxTitle")} description={t("sandboxPageHint")}>
      <StatusGroup sandbox={sandbox} language={settings.language} t={t} />
      {own !== "loading" && <SandboxBackendRows t={t} />}
      {canExist && <TierGroup sandbox={sandbox} language={settings.language} t={t} />}
      {(canExist || sandbox.status.state === "ready") && (
        <Group>
          <Row label={t("sandboxNetwork")} description={t("sandboxNetworkHint")}>
            <Toggle
              checked={settings.sandboxNetwork === true}
              onChange={(sandboxNetwork) => onUpdate({ sandboxNetwork })}
              label={t("sandboxNetwork")}
            />
          </Row>
        </Group>
      )}
      {canExist && <DiskGroup sandbox={sandbox} language={settings.language} t={t} />}
    </Page>
  );
}

interface PartProps {
  sandbox: SandboxState;
  language: string;
  t: Translate;
}

interface StatusView {
  icon: IconName;
  tone: string;
  label: string;
  text: string | null;
}

/** What the page says about Draggy's own sandbox, one case per state. */
function statusView({ sandbox, language, t }: PartProps): StatusView {
  const status = ownSandbox(sandbox.status);
  const warning = (label: string, text: string): StatusView => ({
    icon: "warning-circle",
    tone: "text-warn",
    label: t(label),
    text: `${text} ${t("sandboxSetupFailedAsks")}`,
  });
  if (sandbox.installing) {
    const { progress } = sandbox;
    const received = progress && progress.received < progress.total;
    const text = received ? formatTransferred(progress.received, progress.total, language) : t("sandboxUnpacking");
    return { icon: "download-simple", tone: "text-text-secondary", label: t("sandboxStateSettingUp"), text: progress && text };
  }
  switch (status.state) {
    case "loading":
      return { icon: "shield", tone: "text-text-secondary", label: t("sandboxChecking"), text: null };
    case "macos":
      return { icon: "shield", tone: "text-text-secondary", label: t("sandboxStateUnavailable"), text: t("sandboxIntelMac") };
    case "unavailable":
      return warning("sandboxStateUnavailable", asSentence(t(UNAVAILABLE[status.reason])));
    case "failed":
      return warning("sandboxStateNotWorking", status.error);
    case "ready": {
      const { backend } = sandbox.status;
      if (backend === "docker" || backend === "ssh") {
        const place = t(backend === "docker" ? "sandboxBackendDocker" : "sandboxBackendSsh");
        return { icon: "check-circle", tone: "text-ok", label: t("onbPartReady"), text: fill(t("sandboxElsewhere"), { place }) };
      }
      if (sandbox.bootGitAway !== null) {
        const text = fill(t("sandboxBootGitAway"), { path: sandbox.bootGitAway });
        return { icon: "warning-circle", tone: "text-warn", label: t("sandboxStateNotStarted"), text };
      }
      if (sandbox.bootFailure !== null) return warning("sandboxStateNotStarted", sandbox.bootFailure);
      return { icon: "check-circle", tone: "text-ok", label: t("onbPartReady"), text: t("sandboxReadyHint") };
    }
    case "missing":
    case "needsWsl": {
      const failure = sandboxFailureText(sandbox, t, language);
      if (failure !== null) return warning("onbSandboxFailed", asSentence(failure));
      if (status.state === "needsWsl") return warning("sandboxStateMissing", asSentence(t(UNAVAILABLE[status.reason])));
      return {
        icon: "shield",
        tone: "text-text-secondary",
        label: t("sandboxStateMissing"),
        text: `${t("sandboxSetupFailedAsks")} ${fill(t("sandboxTierSize"), { size: formatBytes(status.bytes, language) })}`,
      };
    }
  }
}

function StatusGroup({ sandbox, language, t }: PartProps) {
  const [asking, setAsking] = useState(false);
  const { icon, tone, label, text } = statusView({ sandbox, language, t });
  const { installing, progress } = sandbox;
  return (
    <Group title={t("sandboxStatus")}>
      <Row
        label={t("sandboxTitle")}
        icon={<Icon name={icon} size={18} className={tone} />}
        description={
          <>
            <span className="block text-text-primary">{label}</span>
            {text}
          </>
        }
      >
        <StatusActions sandbox={sandbox} language={language} t={t} onSetUp={() => setAsking(true)} />
      </Row>
      {installing && (
        <Block>
          <ProgressLine
            label={label}
            progress={progress && progress.received < progress.total ? progress.received / progress.total : undefined}
          />
        </Block>
      )}
      {asking && <SandboxSetUpDialog onClose={() => setAsking(false)} t={t} />}
    </Group>
  );
}

/** The way on from each state: set up, try again, other tools, or look again. */
function StatusActions({ sandbox, language, t, onSetUp }: PartProps & { onSetUp: () => void }) {
  const status = ownSandbox(sandbox.status);
  const { installing, checking, failure, bootFailure, progress } = sandbox;
  if (installing) {
    // Only a download can be stopped, not the check and unpack after it or Windows' own steps before it.
    const downloading = progress && progress.received < progress.total;
    return downloading ? <Button onClick={cancelSandboxDownload}>{t("cancel")}</Button> : null;
  }
  const tryAgain = (onClick: () => void) => (
    <Button disabled={checking} onClick={onClick}>
      {t(checking ? "sandboxChecking" : "sandboxTryAgain")}
    </Button>
  );
  if (status.state === "missing" || status.state === "needsWsl") {
    if (failure === null) {
      return (
        <Button tone="primary" disabled={checking} onClick={onSetUp}>
          {t(status.state === "needsWsl" ? "sandboxWslSetUp" : "sandboxSetUp")}
        </Button>
      );
    }
    const instead = tierInstead(sandbox);
    return (
      <div className="flex flex-wrap items-center gap-2">
        {tryAgain(() => void setUpSandbox())}
        {instead && <UseTierButton tier={instead} language={language} t={t} />}
      </div>
    );
  }
  if (status.state === "unavailable" || status.state === "failed") return tryAgain(() => void refreshSandbox(true));
  if (status.state === "ready" && sandbox.status.backend !== "docker" && sandbox.status.backend !== "ssh" && bootFailure !== null) {
    return tryAgain(() => void retryBoot());
  }
  return null;
}

function UseTierButton({ tier, language, t }: { tier: SandboxTierInfo; language: string; t: Translate }) {
  const size = formatBytes(tier.downloadBytes ?? 0, language);
  return (
    <Button tone="primary" onClick={() => void ensureSandbox(false, tier.id)}>
      {fill(t("sandboxUseTier"), { tier: sandboxTierName(tier.id, t), size })}
    </Button>
  );
}

/** The sandbox's pre-loaded tools. A set-up sandbox downloads another tier only after a yes; one that is not set up
 * only remembers the choice. */
function TierGroup({ sandbox, language, t }: PartProps) {
  const [switching, setSwitching] = useState<SandboxTierInfo | null>(null);
  const { status, installing } = sandbox;
  const tiers = sandboxTiers(status);
  const ready = ownSandbox(status).state === "ready";
  if (!status.selectedTier || tiers.length === 0) return null;
  // Without a sandbox the failure shows in the status row; a failed switch leaves a ready one, so it shows here.
  const failure = ready && !installing ? sandboxFailureText(sandbox, t, language) : null;
  return (
    <Group>
      <SandboxTierRow
        tiers={tiers}
        value={status.selectedTier}
        onChange={(id) => {
          const tier = tiers.find((info) => info.id === id);
          if (!tier || installing) return;
          if (ready) setSwitching(tier);
          else void chooseSandboxTier(tier.id);
        }}
        note={failure === null ? undefined : `${t("sandboxSetupFailed")} ${failure}`}
        language={language}
        t={t}
      />
      {switching && switching.downloadBytes !== null && (
        <ConfirmDialog
          title={fill(t("sandboxTierSwitchTitle"), { tier: sandboxTierName(switching.id, t) })}
          body={fill(t("sandboxTierSwitchBody"), {
            tier: sandboxTierName(switching.id, t),
            size: formatBytes(switching.downloadBytes, language),
          })}
          confirmLabel={t("sandboxConfirmDownload")}
          cancelLabel={t("cancel")}
          tone="primary"
          onCancel={() => setSwitching(null)}
          onConfirm={() => {
            setSwitching(null);
            void switchSandboxTier(switching.id);
          }}
        />
      )}
    </Group>
  );
}

/** What the sandbox takes on disk, and its removal. */
function DiskGroup({ sandbox, language, t }: PartProps) {
  const [storage, setStorage] = useState<SandboxStorage | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const { status, installing } = sandbox;
  const state = ownSandbox(status).state;

  useEffect(() => {
    let live = true;
    void window.draggy?.sandbox
      ?.storage?.()
      .then((next) => {
        if (live) setStorage(next);
      })
      .catch(swallowed("settings", "without the sizes the row still offers the removal"));
    return () => {
      live = false;
    };
    // Read again once a removal ends: one read while it ran still counted the files left then.
  }, [state, installing, status.tier, removing]);

  const used = storage?.bytes ? fill(t("sandboxDiskUsed"), { size: formatBytes(storage.bytes, language) }) : null;
  const wsl = storage && storage.bytes === null && state === "ready" ? t("sandboxDiskWsl") : null;
  const free = storage?.freeBytes ? fill(t("sandboxDiskFree"), { size: formatBytes(storage.freeBytes, language) }) : null;
  const remove = async () => {
    setConfirming(false);
    setRemoving(true);
    const failed = await removeSandbox();
    setFailure(failed === SANDBOX_BUSY ? t(SANDBOX_BUSY) : failed);
    setRemoving(false);
  };
  return (
    <Group>
      <Row label={t("sandboxDisk")} description={failure ?? [used ?? wsl, free].filter(Boolean).join(" ")}>
        {(state === "ready" || Boolean(storage?.bytes)) && (
          <Button tone="danger" disabled={installing || removing} onClick={() => setConfirming(true)}>
            {t(removing ? "sandboxRemoving" : "sandboxRemove")}
          </Button>
        )}
      </Row>
      {confirming && (
        <ConfirmDialog
          title={t("sandboxRemoveTitle")}
          body={t("sandboxRemoveBody")}
          confirmLabel={t("sandboxRemove")}
          cancelLabel={t("cancel")}
          onCancel={() => setConfirming(false)}
          onConfirm={() => void remove()}
        />
      )}
    </Group>
  );
}

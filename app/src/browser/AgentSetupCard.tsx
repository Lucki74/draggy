import { Icon, type IconName } from "../ui/icons/Icon";
import { ProgressLine } from "../ui/ProgressLine";
import {
  BROWSER_DRIVER_FAILURE_KEYS,
  BROWSER_SANDBOX_CAUSE_KEYS,
  browserDriverMegabytes,
  cancelBrowserDriver,
  installBrowserDriver,
  type BrowserDriverState,
} from "../app/browserDriver";
import type { BrowserDriverSetup, BrowserSandboxBlocked } from "../types";

const PILL = "inline-flex h-8 items-center gap-1.5 rounded-pill px-3.5 text-[0.8125rem] font-semibold transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus";
const PRIMARY = `${PILL} bg-accent text-[var(--accent-text)] hover:bg-[var(--accent-hover)]`;
const SECONDARY = `${PILL} bg-surface-raised text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] hover:bg-surface-base`;

/** What downloading Chrome for Testing means, the same wherever the user is asked: the Browser pane, onboarding
 * and Settings. */
export function AgentBrowserFacts({ t, setup }: { t: (key: string) => string; setup: BrowserDriverSetup }) {
  const verified = t("browserSetupFactVerifiedDetail")
    .replace("{version}", setup.version)
    .replace("{size}", browserDriverMegabytes(setup.bytes))
    .replace("{disk}", browserDriverMegabytes(setup.diskBytes));
  // Only the folder path breaks inside a word, where it has no space to wrap at; the rest of the text wraps at spaces.
  const [beforeFolder, afterFolder] = t("browserSetupFactStoredDetail").split("{folder}");
  const facts: { icon: IconName; tone: string; title: string; detail: React.ReactNode }[] = [
    { icon: "shield-check", tone: "text-ok", title: t("browserSetupFactVerifiedTitle"), detail: verified },
    {
      icon: "hard-drive",
      tone: "text-text-secondary",
      title: t("browserSetupFactStoredTitle"),
      detail: (
        <>
          {beforeFolder}
          <span className="wrap-anywhere">{setup.folder}</span>
          {afterFolder}
        </>
      ),
    },
    { icon: "power", tone: "text-text-secondary", title: t("browserSetupFactOnDemandTitle"), detail: t("browserSetupFactOnDemandDetail") },
    { icon: "lock-simple", tone: "text-text-secondary", title: t("browserIsolatedProfile"), detail: t("browserSetupFactIsolatedDetail") },
    { icon: "eye-slash", tone: "text-text-tertiary", title: t("browserSetupFactVisionTitle"), detail: t("browserSetupFactVisionDetail") },
  ];
  return (
    <ul className="flex flex-col gap-2 rounded-[10px] border border-rule bg-surface-canvas px-3 py-2.5">
      {facts.map((fact) => (
        <li key={fact.icon} className="flex items-start gap-2 text-[0.71875rem] leading-[1.4] text-text-secondary">
          <Icon name={fact.icon} size={14} className={`mt-px flex-shrink-0 ${fact.tone}`} />
          <span>
            <strong className="font-semibold text-text-primary">{fact.title}</strong> ·{" "}
            {fact.detail}
          </span>
        </li>
      ))}
    </ul>
  );
}

/** Where Chrome's sandbox cannot start, why there is no agent browser: in the Browser pane's Agent setup tab, and in
 * onboarding when the status changes to it on the step. */
export function AgentBrowserUnavailableCard({ t, blocked }: { t: (key: string) => string; blocked: BrowserSandboxBlocked }) {
  return (
    <div className="w-full max-w-[396px] rounded-2xl border border-rule-strong bg-surface-base p-5 shadow-md">
      <div className="mb-3 flex items-center gap-3">
        <div className="flex h-9 w-9 flex-shrink-0 items-center justify-center rounded-[10px] border border-rule bg-surface-canvas text-text-secondary">
          <Icon name="warning" size={18} />
        </div>
        <h2 className="min-w-0 text-[0.90625rem] font-semibold text-text-primary">{t("agentBrowserNoSandboxTitle")}</h2>
      </div>
      <p className="mb-2 break-words text-[0.78125rem] leading-[1.55] text-text-secondary">{t(BROWSER_SANDBOX_CAUSE_KEYS[blocked.cause])}</p>
      <p className="text-[0.78125rem] leading-[1.55] text-text-secondary">{t("agentBrowserNoSandboxDetail")}</p>
    </div>
  );
}

/** The offer to download Chrome for Testing on macOS and Linux, so the agent can browse: in the Browser pane's
 * Agent setup tab and in onboarding. Nothing downloads until its button is pressed. */
export default function AgentSetupCard({
  t,
  driver,
  setup,
  onNotNow,
}: {
  t: (key: string) => string;
  driver: BrowserDriverState;
  setup: BrowserDriverSetup;
  onNotNow: () => void;
}) {
  const { status, installing, progress, failure } = driver;
  const busy = installing || status.state === "installing";
  const percent = progress && progress.total > 0 ? Math.floor((progress.received / progress.total) * 100) : 0;

  return (
    <div className="w-full max-w-[396px] rounded-2xl border border-rule-strong bg-surface-base p-5 shadow-md" data-agent-setup>
      <div className="mb-3 flex items-center gap-3">
        <div className="flex h-9 w-9 flex-shrink-0 items-center justify-center rounded-[10px] border border-accent/45 bg-accent-soft text-accent-ink">
          <Icon name="download-simple" size={18} />
        </div>
        <div className="min-w-0">
          <h2 className="text-[0.90625rem] font-semibold text-text-primary">{t("browserSetupTitle")}</h2>
          <p className="mt-0.5 font-mono text-[0.65625rem] text-text-tertiary">{t("browserSetupPlatform")}</p>
        </div>
      </div>
      <p className="mb-3.5 text-[0.78125rem] leading-[1.55] text-text-secondary">{t("browserSetupIntro")}</p>
      <div className="mb-4">
        <AgentBrowserFacts t={t} setup={setup} />
      </div>
      {!busy && failure && (
        <p role="alert" className="mb-3 flex items-start gap-2 text-[0.75rem] leading-[1.4] text-danger">
          <Icon name="warning" size={14} className="mt-px flex-shrink-0" />
          {t(BROWSER_DRIVER_FAILURE_KEYS[failure])}
        </p>
      )}
      {busy ? (
        <div className="flex items-center gap-3">
          <div className="min-w-0 flex-1">
            <p className="mb-1.5 text-[0.75rem] text-text-secondary">
              {t(progress?.phase === "extract" ? "agentBrowserUnpacking" : "agentBrowserDownloading").replace("{percent}", String(percent))}
            </p>
            <ProgressLine progress={percent / 100} label={t("browserSetupTitle")} />
          </div>
          <button type="button" onClick={() => void cancelBrowserDriver()} className={SECONDARY}>
            {t("cancel")}
          </button>
        </div>
      ) : (
        status.state === "missing" && (
          <div className="flex flex-wrap items-center gap-2">
            <button type="button" onClick={() => void installBrowserDriver()} className={PRIMARY}>
              {failure ? t("browserRetry") : t("browserSetupEnable").replace("{size}", browserDriverMegabytes(setup.bytes))}
            </button>
            <button type="button" onClick={onNotNow} className={SECONDARY}>
              {t("browserSetupNotNow")}
            </button>
          </div>
        )
      )}
      {status.state === "ready" && (
        <p className="flex items-center gap-2 text-[0.75rem] text-text-secondary">
          <Icon name="check-circle" size={14} filled className="flex-shrink-0 text-ok" />
          {t("browserSetupDone")}
        </p>
      )}
      <p className="mt-3 text-[0.6875rem] leading-[1.45] text-text-tertiary">{t("browserSetupFootnote")}</p>
    </div>
  );
}

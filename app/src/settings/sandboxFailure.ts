import { formatBytes } from "../formatBytes";
import { uiLocale } from "../i18n";
import { fill } from "../onboarding/text";
import type { SandboxState } from "../app/sandbox";
import type { SandboxSetupFailure } from "../types";
import { sandboxTierName } from "./sandboxTierText";

type Translate = (key: string) => string;

/** Why the sandbox cannot start, each the end of a sentence that begins with "cannot start here:". */
export const UNAVAILABLE = {
  arch: "sandboxUnavailableArch",
  noKvm: "sandboxUnavailableNoKvm",
  kvmDenied: "sandboxUnavailableKvmDenied",
  noHypervisor: "sandboxUnavailableNoHypervisor",
  noLauncher: "sandboxUnavailableNoLauncher",
  launcherBlocked: "sandboxUnavailableLauncherBlocked",
  noLibkrun: "sandboxUnavailableNoLibkrun",
  noZstd: "sandboxUnavailableNoZstd",
  noWsl: "sandboxUnavailableNoWsl",
  wslOld: "sandboxUnavailableWslOld",
  noVirtualization: "sandboxUnavailableNoVirtualization",
  restartPending: "sandboxUnavailableRestartPending",
} as const;

function reasonText(failure: SandboxSetupFailure, language: string, t: Translate): string {
  switch (failure.reason) {
    case "notPublished":
      return failure.tier ? fill(t("sandboxFailTier"), { tier: sandboxTierName(failure.tier, t) }) : t("sandboxFailFiles");
    case "offline":
      return t("sandboxFailOffline");
    case "interrupted":
      return t("sandboxFailInterrupted");
    case "server":
      return fill(t("sandboxFailServer"), { status: String(failure.status) });
    case "mismatch":
      return t("sandboxFailMismatch");
    case "diskFull":
      if (failure.needed === 0) return t("sandboxFailDiskFull");
      return fill(t("sandboxFailDisk"), {
        needed: formatBytes(failure.needed, language),
        free: formatBytes(Math.max(1, failure.free), language),
      });
    case "other":
      return failure.detail;
  }
}

/** Why the last setup failed, for people, to follow "Setup failed:"; null when it did not fail. */
export function sandboxFailureText(
  { failure, failureReason, wslOffline }: Pick<SandboxState, "failure" | "failureReason" | "wslOffline">,
  t: Translate,
  language = uiLocale(),
): string | null {
  if (failure === null) return null;
  const text = failureReason ? reasonText(failureReason, language, t) : failure;
  return wslOffline ? `${text} ${t("sandboxWslOffline")}` : text;
}

/** A text that follows a colon elsewhere, as a sentence of its own. A name like macOS keeps its small letter. */
export const asSentence = (text: string) =>
  /^\p{Ll}+\p{Lu}/u.test(text) ? text : text.charAt(0).toLocaleUpperCase() + text.slice(1);

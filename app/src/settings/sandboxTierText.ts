import { formatBytes } from "../formatBytes";
import { fill } from "../onboarding/text";
import type { SandboxTierId, SandboxTierInfo } from "../types";

const NAMES: Record<SandboxTierId, string> = {
  minimal: "sandboxTierMinimal",
  standard: "sandboxTierStandard",
  full: "sandboxTierFull",
};

const HINTS: Record<SandboxTierId, string> = {
  minimal: "sandboxTierMinimalHint",
  standard: "sandboxTierStandardHint",
  full: "sandboxTierFullHint",
};

export function sandboxTierName(tier: SandboxTierId, t: (key: string) => string): string {
  return t(NAMES[tier]);
}

/** What a tier pre-loads and, once published, how much it downloads. */
export function sandboxTierDescription(info: SandboxTierInfo, language: string, t: (key: string) => string): string {
  const size = info.downloadBytes === null ? t("sandboxTierNotPublished") : fill(t("sandboxTierSize"), { size: formatBytes(info.downloadBytes, language) });
  return `${t(HINTS[info.id])} ${size}`;
}

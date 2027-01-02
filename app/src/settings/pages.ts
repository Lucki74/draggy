import { DEPTH_IDS, DEPTHS } from "../research/run";
import { supportedEfforts } from "../ai/effort";
import type { IconName } from "../ui/icons/Icon";

/** Every settings page, by what it is about. The Chat page changes nothing in Code, and the reverse;
 * a setting both use is in another group. Labels are translation keys. */

export type SettingsTab =
  | "general"
  | "appearance"
  | "models"
  | "providers"
  | "web"
  | "usage"
  | "memory"
  | "data"
  | "diagnostics"
  | "sandbox"
  | "api"
  | "chat"
  | "talk"
  | "library"
  | "extensions"
  | "remote"
  | "code"
  | "projects"
  | "hooks"
  | "routines"
  | "permissions";

/** What to land on when a page opens: a section or row by its translation key, or a provider by its id. */
export type SettingsTarget = { setting: string } | { provider: string };

/** Opens a settings page, at its top without a target. */
export type OpenSettings = (tab: SettingsTab, target?: SettingsTarget) => void;

export interface SettingsPageEntry {
  id: SettingsTab;
  label: string;
  icon: IconName;
}

export interface SettingsGroupEntry {
  id: "app" | "models" | "work" | "knowledge" | "safety";
  label: string;
  pages: SettingsPageEntry[];
}

export const SETTINGS_GROUPS: SettingsGroupEntry[] = [
  {
    id: "app",
    label: "settingsApp",
    pages: [
      { id: "general", label: "settingsGeneral", icon: "gear-six" },
      { id: "appearance", label: "appearance", icon: "palette" },
      { id: "usage", label: "statistics", icon: "chart-bar" },
      { id: "data", label: "data", icon: "database" },
      { id: "remote", label: "remoteAccess", icon: "scan" },
      { id: "diagnostics", label: "diagnostics", icon: "terminal-window" },
    ],
  },
  {
    id: "models",
    label: "settingsAiModels",
    pages: [
      { id: "providers", label: "providers", icon: "cloud" },
      { id: "models", label: "models", icon: "cpu" },
      { id: "api", label: "apiServer", icon: "plug" },
    ],
  },
  {
    id: "work",
    label: "settingsChatAndCode",
    pages: [
      { id: "chat", label: "chatMode", icon: "chat-circle" },
      { id: "code", label: "codeMode", icon: "code" },
      { id: "talk", label: "talk", icon: "waveform" },
      { id: "projects", label: "projects", icon: "folder-simple" },
      { id: "routines", label: "routinesPage", icon: "clock" },
      { id: "hooks", label: "hooksPage", icon: "plug" },
    ],
  },
  {
    id: "knowledge",
    label: "settingsKnowledge",
    pages: [
      { id: "web", label: "webPage", icon: "globe-simple" },
      { id: "library", label: "library", icon: "books" },
      { id: "memory", label: "memoryPage", icon: "brain" },
      { id: "extensions", label: "extensions", icon: "puzzle-piece" },
    ],
  },
  {
    id: "safety",
    label: "settingsSafety",
    pages: [
      { id: "permissions", label: "permissions", icon: "shield-check" },
      { id: "sandbox", label: "sandboxTitle", icon: "shield" },
    ],
  },
];

type Translate = (key: string) => string;

/** Translation keys for each effort level's name. */
export const EFFORT_LABELS = {
  auto: "effortAuto",
  off: "effortOff",
  low: "effortLow",
  medium: "effortMedium",
  high: "effortHigh",
  max: "effortMax",
} as const;

/** A level's name. Auto adds the level the endpoint says it runs at, where it names one. */
export function effortName(t: Translate, level: keyof typeof EFFORT_LABELS, endpointDefault?: string | null): string {
  if (level !== "auto" || !endpointDefault) return t(EFFORT_LABELS[level]);
  const known = supportedEfforts([endpointDefault])?.[0];
  return `${t("effortAuto")} (${known ? t(EFFORT_LABELS[known]).toLowerCase() : endpointDefault})`;
}

/** The effort levels as segmented options, in the order given. Chat passes its allowed levels. */
export const effortOptions = (
  t: Translate,
  levels: readonly (keyof typeof EFFORT_LABELS)[] = ["auto", "off", "low", "medium", "high", "max"],
) => levels.map((id) => ({ id, label: t(EFFORT_LABELS[id]) }));

/** The web search engines a user can choose, "auto" first. Every one is keyless. */
export const SEARCH_PROVIDER_IDS = ["auto", "bing", "brave-html", "duckduckgo", "ecosia", "mojeek", "yahoo", "startpage"] as const;

/** The web search engines, for the Web page and the setup's Preferences step alike. */
export const searchProviderOptions = (t: Translate) =>
  SEARCH_PROVIDER_IDS.map((id) => ({
    id,
    label: t(`provider_${id.replace(/-/g, "_")}`),
  }));

const DEPTH_NAMES = { quick: "researchDepthQuick", standard: "researchDepthStandard", deep: "researchDepthDeep" } as const;

/** Each depth with what it may use at most: "Quick: 2 min, 12 pages". */
export const researchDepthOptions = (t: Translate) =>
  DEPTH_IDS.map((id) => ({
    id,
    label: t("researchDepthLimit")
      .replace("{depth}", t(DEPTH_NAMES[id]))
      .replace("{minutes}", String(DEPTHS[id].wallMs / 60_000))
      .replace("{pages}", String(DEPTHS[id].maxSources)),
  }));

export const researchKeepOptions = (t: Translate) => [
  { id: "forever" as const, label: t("deleteNever") },
  { id: "90" as const, label: t("deleteAfter90") },
  { id: "30" as const, label: t("deleteAfter30") },
];

export const newChatStartOptions = (t: Translate) => [
  { id: "defaults" as const, label: t("newChatStartDefaults") },
  { id: "last" as const, label: t("newChatStartLast") },
];

export const webOptions = (t: Translate) => [
  { id: "on" as const, label: t("webOn") },
  { id: "off" as const, label: t("webOff") },
];

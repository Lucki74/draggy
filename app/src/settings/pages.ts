import { DEPTH_IDS, DEPTHS } from "../research/run";
import type { IconName } from "../ui/icons/Icon";

/** Every settings page, in three groups: the app as a whole, Chat, and Code. Nothing on a Chat page
 * changes Code, and the reverse. Labels are translation keys. */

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

export interface SettingsPageEntry {
  id: SettingsTab;
  label: string;
  icon: IconName;
}

export interface SettingsGroupEntry {
  id: "app" | "chat" | "code";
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
      { id: "models", label: "models", icon: "cpu" },
      { id: "providers", label: "providers", icon: "cloud" },
      { id: "web", label: "webSearchPage", icon: "globe-simple" },
      { id: "usage", label: "statistics", icon: "chart-bar" },
      { id: "memory", label: "memoryPage", icon: "brain" },
      { id: "data", label: "data", icon: "database" },
      { id: "diagnostics", label: "diagnostics", icon: "terminal-window" },
      { id: "sandbox", label: "sandboxTitle", icon: "shield" },
      { id: "extensions", label: "extensions", icon: "puzzle-piece" },
      { id: "remote", label: "remoteAccess", icon: "scan" },
      { id: "api", label: "apiServer", icon: "plug" },
    ],
  },
  {
    id: "chat",
    label: "chatMode",
    pages: [
      { id: "chat", label: "preferences", icon: "chat-circle" },
      { id: "talk", label: "talk", icon: "waveform" },
      { id: "library", label: "library", icon: "books" },
    ],
  },
  {
    id: "code",
    label: "codeMode",
    pages: [
      { id: "code", label: "preferences", icon: "code" },
      { id: "projects", label: "projects", icon: "folder-simple" },
      { id: "hooks", label: "hooksPage", icon: "plug" },
      { id: "routines", label: "routinesPage", icon: "clock" },
      { id: "permissions", label: "permissions", icon: "shield-check" },
    ],
  },
];

type Translate = (key: string) => string;

/** The thinking choices, shared by Chat's and Code's preferences. */
/** Translation keys for each effort level's name. */
export const EFFORT_LABELS = {
  off: "effortOff",
  low: "effortLow",
  medium: "effortMedium",
  high: "effortHigh",
  max: "effortMax",
} as const;

/** The effort levels as segmented options, in the order given. Chat passes its allowed levels. */
export const effortOptions = (
  t: Translate,
  levels: readonly (keyof typeof EFFORT_LABELS)[] = ["off", "low", "medium", "high", "max"],
) => levels.map((id) => ({ id, label: t(EFFORT_LABELS[id]) }));

/** The web search engines a user can choose, "auto" first. Every one is keyless. */
export const SEARCH_PROVIDER_IDS = ["auto", "bing", "brave-html", "duckduckgo", "ecosia", "mojeek", "yahoo", "startpage"] as const;

/** The web search engines, for the Web search page and the setup's Preferences step alike. */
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

export function groupOf(tab: SettingsTab): SettingsGroupEntry {
  return SETTINGS_GROUPS.find((group) => group.pages.some((page) => page.id === tab)) ?? SETTINGS_GROUPS[0];
}

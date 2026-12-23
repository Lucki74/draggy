import type { IconName } from "../ui/icons/Icon";

/** Every settings page, in three groups: the app as a whole, Chat, and Code. Nothing on a Chat page
 * changes Code, and the reverse. Labels are translation keys. */

export type SettingsTab =
  | "general"
  | "updates"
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
  /** Translation keys of the rows on the page, so search finds a setting by its own name. */
  keywords?: string[];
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
      { id: "general", label: "settingsGeneral", icon: "palette", keywords: ["appearance", "theme", "language", "textSize", "showMetrics", "onbRunAgain"] },
      { id: "updates", label: "settingsUpdates", icon: "arrow-clockwise", keywords: ["checkUpdatesButton", "updateVersions", "updateChannel"] },
      { id: "models", label: "models", icon: "cpu", keywords: ["installed", "downloadModel", "embeddingModel", "contextGroup", "fixedContextSize", "library"] },
      { id: "providers", label: "providers", icon: "cloud", keywords: ["onThisComputer", "apiKeysGroup", "accountsGroup"] },
      { id: "web", label: "webSearchPage", icon: "globe-simple", keywords: ["searchProvider", "provider_bing", "provider_mojeek", "openAlexKey", "githubToken", "researchModelStart", "researchMaxDepth", "researchKeep"] },
      { id: "usage", label: "statistics", icon: "chart-bar" },
      { id: "memory", label: "memoryPage", icon: "brain", keywords: ["memoryEnabled", "memoryProactive", "memoryAboutYou"] },
      { id: "data", label: "data", icon: "database", keywords: ["conversations", "messages", "attachments", "attachmentSize", "clearChats", "clearSessions", "eraseData"] },
      { id: "diagnostics", label: "diagnostics", icon: "terminal-window", keywords: ["openLogFolder", "diagVerbose", "diagViewer", "diagExport"] },
      { id: "sandbox", label: "sandboxTitle", icon: "shield", keywords: ["sandboxBackend", "sandboxTier", "sandboxNetwork", "sandboxDisk"] },
      { id: "extensions", label: "extensions", icon: "puzzle-piece", keywords: ["toolSearchThreshold"] },
      { id: "remote", label: "remoteAccess", icon: "scan", keywords: ["remoteEnable", "remotePair", "remotePaired", "remoteProject"] },
      { id: "api", label: "apiServer", icon: "plug" },
    ],
  },
  {
    id: "chat",
    label: "chatMode",
    pages: [
      { id: "chat", label: "preferences", icon: "chat-circle", keywords: ["model", "thinking", "webAccess", "customInstructions"] },
      { id: "talk", label: "talk", icon: "waveform", keywords: ["voiceEngine", "naturalVoice", "systemVoice", "talkModel", "speed", "voiceSounds", "voicePack", "voiceInputMode"] },
      { id: "library", label: "library", icon: "books", keywords: ["enableLibrary", "indexedFolders"] },
    ],
  },
  {
    id: "code",
    label: "codeMode",
    pages: [
      { id: "code", label: "preferences", icon: "code", keywords: ["model", "thinking", "webAccess", "defaultPermission", "customInstructions"] },
      { id: "projects", label: "projects", icon: "folder-simple", keywords: ["projectName", "projectFolder", "permissionMode"] },
      { id: "hooks", label: "hooksPage", icon: "plug", keywords: ["hooksUserGroup", "hooksCommand", "hooksMatcher", "hooksProject"] },
      { id: "routines", label: "routinesPage", icon: "clock", keywords: ["routineName", "routineSchedule", "routinePrompt", "routineRunNow"] },
      { id: "permissions", label: "permissions", icon: "shield-check", keywords: ["alwaysAllow", "neverAllow"] },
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

export const researchDepthOptions = (t: Translate) => [
  { id: "quick" as const, label: t("researchDepthQuick") },
  { id: "standard" as const, label: t("researchDepthStandard") },
  { id: "deep" as const, label: t("researchDepthDeep") },
];

export const researchKeepOptions = (t: Translate) => [
  { id: "forever" as const, label: t("keepForever") },
  { id: "90" as const, label: t("keep90") },
  { id: "30" as const, label: t("keep30") },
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

/** The pages whose name or one of whose settings matches `query`, with the setting that matched
 * when it was not the page name itself. Case and accents are ignored. */
export function searchSettings(query: string, t: Translate): { page: SettingsPageEntry; match?: string }[] {
  const fold = (text: string) => text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
  const needle = fold(query.trim());
  if (!needle) return [];
  const results: { page: SettingsPageEntry; match?: string }[] = [];
  for (const group of SETTINGS_GROUPS) {
    for (const page of group.pages) {
      if (fold(t(page.label)).includes(needle)) {
        results.push({ page });
        continue;
      }
      const hit = page.keywords?.map(t).find((label) => fold(label).includes(needle));
      if (hit) results.push({ page, match: hit });
    }
  }
  return results;
}

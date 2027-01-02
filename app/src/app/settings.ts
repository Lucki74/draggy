import { useCallback, useEffect, useRef, useState } from "react";
import type { AppSettings } from "../types";
import { SETTINGS_KEY, parseSettings, requireLocalWrite, storageBackend } from "../storage";
import { writeLocalStorage } from "../utils";
import { logRendererEvent, logSwallow, swallowed } from "../logger";
import { DEFAULT_ACCENT } from "./accent";
import { exportThemePacksBackup, paintAppearance, restoreThemePacksBackup } from "./themePacks";
import { EFFORT_DEFAULT, effortFromLegacy, isEffortLevel } from "../ai/effort";
import { DEFAULT_BUDGETS } from "../stats/budget";
import { turnPricer } from "../stats/pricing";
import { resolveDisplayMoney, setDisplayMoney } from "../stats/displayMoney";
import { sanitizeRoutines } from "../routines/store";
import { sanitizePresets } from "../ai/sampling";
import { sanitizeFavoriteModels } from "../providers/favoriteModels";
import { sanitizePersonas } from "../chat/personas";
import { sanitizeSavedPrompts } from "../chat/savedPrompts";
import { SEARCH_PROVIDER_IDS } from "../settings/pages";
import { TRANSCRIPT_VIEWS } from "../chat/transcriptView";
import { sanitizeOpenPanes } from "./rememberedPanes";

/** Thinking modes before the five effort levels, and the key each one became. */
const LEGACY_EFFORT_KEYS = [
  ["thinkingMode", "effort", "defaultEffort"],
  ["codeThinkingMode", "codeEffort", "codeDefaultEffort"],
] as const;

export const defaultSettings: AppSettings = {
  // Only a new install gets this: anyone with saved settings keeps the theme they saved.
  theme: "system",
  accent: DEFAULT_ACCENT,
  textSize: 13,
  language: "en",
  // Empty means "not chosen yet": the startup screen adopts whatever is
  // already installed, and sizes a model to the graphics card if nothing is.
  modelName: "",
  customInstructions: [],
  personas: [],
  effort: EFFORT_DEFAULT,
  defaultEffort: EFFORT_DEFAULT,
  knowsAuto: true,
  nameChats: true,
  allowMaxInChat: true,
  newChatStart: "last",
  slowModelThinking: false,
  memoryEnabled: true,
  memoryProactive: true,
  colibriLossy: false,
  webMode: "on",
  browserActions: true,
  drawingScripts: true,
  agentRuntime: "web",
  voiceName: "",
  voiceModel: "",
  voiceEngine: "neural",
  neuralVoice: "F1",
  cloudProvider: "",
  cloudVoice: "",
  cloudModel: "",
  voiceSounds: true,
  interfaceSounds: false,
  voiceRate: 1,
  voiceInputMode: "hands-free",
  searchProvider: "auto",
  researchModelStart: true,
  researchMaxDepth: "deep",
  researchKeep: "forever",
  subagents: true,
  skillSuggestions: true,
  subagentConcurrency: 2,
  subagentTurnLimit: null,
  subagentWorktrees: false,
  codeModel: "",
  planModel: "",
  constrainedToolCalls: true,
  // One or two servers stay fully declared; past twenty the list costs thousands of tokens on every request.
  toolSearchThreshold: 20,
  summaryModel: "",
  auxModel: "",
  codeInstructions: [],
  codeEffort: EFFORT_DEFAULT,
  codeDefaultEffort: EFFORT_DEFAULT,
  codeWebMode: "on",
  codePermissionMode: "smart",
  permissionRules: [],
  libraryEnabled: true,
  embedModel: "",
  showMetrics: false,
  answerNotices: true,
  keepAwake: false,
  compactLimit: null,
  fixedContextSize: null,
  imageModel: { source: "local", model: "" },
  imageResolution: "1024x1024",
  budgets: DEFAULT_BUDGETS,
  hooks: [],
  savedPrompts: [],
  routines: [],
  samplingPresets: [],
  hookTrust: {},
  priceRefresh: true,
  autoUpdate: true,
  displayCurrency: "USD",
  favoriteModels: [],
  openPanes: [],
  dockHidden: false,
};

const DEFAULT_TEXT_SIZE = 13;
/** The text size picker's choices: whole pixels from 7 to 16. */
export const TEXT_SIZE_OPTIONS = [7, 8, 9, 10, 11, 12, 13, 14, 15, 16].map((size) => ({ id: String(size), label: `${size} px` }));

/** The text size choices before pixels, by the size nearest their chat text of 13, 15 and 18 px. */
const LEGACY_TEXT_SIZES: Record<string, number> = { sm: 11, base: 13, lg: 16 };

/** A saved text size as a whole pixel from 7 to 16; anything else reads as the default. */
export function textSizePx(raw: unknown): number {
  if (typeof raw !== "number" || !Number.isFinite(raw)) return DEFAULT_TEXT_SIZE;
  return Math.min(16, Math.max(7, Math.round(raw)));
}

/** The root font size for a text size. Styles use rem sized for a 16px root at the default text size. */
export function rootFontSize(textSize: unknown): string {
  return `${(textSizePx(textSize) * 16) / DEFAULT_TEXT_SIZE}px`;
}

const DARK_QUERY = "(prefers-color-scheme: dark)";

const VOICE_MIGRATED_KEY = "draggy.voiceEngineDefault";
const SEARCH_PROVIDERS = new Set<string>(SEARCH_PROVIDER_IDS);
const VALID_LANGUAGES =new Set(["en", "fr", "es", "ru"]);

/** Read synchronously from localStorage rather than awaited from sqlite: the first paint needs the
 * theme and the language before any IPC can answer. */
/** Reads the saved image model, whichever shape it was saved in. A bare string is a local model name. */
export function migrateImageModel(value: unknown): AppSettings["imageModel"] {
  if (typeof value === "string") return { source: "local", model: value };
  if (value && typeof value === "object" && typeof (value as { model?: unknown }).model === "string") {
    const saved = value as { source?: unknown; provider?: unknown; model: string };
    const provider = typeof saved.provider === "string" && saved.provider ? saved.provider : undefined;
    // No provider on OpenRouter serves openai/gpt-5-image any more.
    const model = provider === "openrouter" && saved.model === "openai/gpt-5-image" ? "openai/gpt-5.4-image-2" : saved.model;
    if (saved.source === "cloud" && provider) return { source: "cloud", provider, model };
    return { source: "local", model: saved.model };
  }
  return { source: "local", model: "" };
}

type SavedSettings = Partial<AppSettings> & { braveApiKey?: unknown; searxngUrl?: unknown };

/** The window's own copy. A damaged one is none, as the database may still have a whole one. */
function windowCopy(): SavedSettings | null {
  const saved = localStorage.getItem(SETTINGS_KEY);
  return saved ? parseSettings(saved) : null;
}

export function loadSettings(parsed: SavedSettings | null = windowCopy()): AppSettings {
  if (!parsed) {
    writeLocalStorage(VOICE_MIGRATED_KEY, "1");
    return defaultSettings;
  }

  let migrated = false;
  // Search needs no key or server now: the Brave Search API and SearXNG are gone. A saved choice of
  // either runs the automatic engines, and someone who had set a SearXNG address is told once.
  if (!SEARCH_PROVIDERS.has(String(parsed.searchProvider ?? "auto"))) {
    parsed.searchProvider = "auto";
    migrated = true;
  }
  if ("searxngUrl" in parsed) {
    if (typeof parsed.searxngUrl === "string" && parsed.searxngUrl.trim()) parsed.searxngRemoved = true;
    delete parsed.searxngUrl;
    migrated = true;
  }
  if ("braveApiKey" in parsed) {
    delete parsed.braveApiKey;
    migrated = true;
  }
  if ("samplingPresets" in parsed) parsed.samplingPresets = sanitizePresets(parsed.samplingPresets);
  if ("routines" in parsed) {
    parsed.routines = sanitizeRoutines(parsed.routines);
  }
  // The Telegram gateway is gone, with its settings and its map of chats.
  if ("telegramWorkspaceId" in parsed || "telegramMode" in parsed) {
    delete (parsed as { telegramWorkspaceId?: unknown }).telegramWorkspaceId;
    delete (parsed as { telegramMode?: unknown }).telegramMode;
    localStorage.removeItem("draggy_telegram_chats");
    migrated = true;
  }
  // Auto memory is always on now, with no setting.
  if ("autoMemory" in parsed) {
    delete (parsed as { autoMemory?: unknown }).autoMemory;
    migrated = true;
  }
  // Smart is a permission mode now. Left on, the switch waits for smartMove.ts, which also moves the projects.
  if ("smartApprovals" in parsed && (parsed as { smartApprovals?: unknown }).smartApprovals !== true) {
    delete (parsed as { smartApprovals?: unknown }).smartApprovals;
    migrated = true;
  }
  // The default was Accept edits, which smartMove.ts moves like a chosen one.
  if (!("codePermissionMode" in parsed)) parsed.codePermissionMode = "acceptEdits";
  // Every build is a full release now, so there is no channel to choose.
  if ("updateChannel" in parsed) {
    delete (parsed as { updateChannel?: unknown }).updateChannel;
    migrated = true;
  }
  // Web access is On or Off now. "auto" meant the model chose, which is what On does.
  for (const key of ["webMode", "codeWebMode"] as const) {
    if ((parsed[key] as string | undefined) === "auto") {
      parsed[key] = "on";
      migrated = true;
    }
  }
  if ("agentRuntime" in parsed && parsed.agentRuntime !== "web" && parsed.agentRuntime !== "core") {
    parsed.agentRuntime = "web";
    migrated = true;
  }
  if ("permissionRules" in parsed && !Array.isArray(parsed.permissionRules)) {
    parsed.permissionRules = [];
    migrated = true;
  }
  if (parsed.language && !VALID_LANGUAGES.has(parsed.language)) {
    parsed.language = "en";
    migrated = true;
  }
  // The image model was a bare local name. It is now { source, provider?, model }.
  const imageModel = migrateImageModel((parsed as { imageModel?: unknown }).imageModel);
  if (JSON.stringify((parsed as { imageModel?: unknown }).imageModel) !== JSON.stringify(imageModel)) {
    (parsed as { imageModel?: unknown }).imageModel = imageModel;
    migrated = true;
  }

  // The neural voice is the default now. Someone saved on the old default "system" without ever
  // naming a system voice never chose it, so they move over once; a later choice sticks.
  if (!localStorage.getItem(VOICE_MIGRATED_KEY)) {
    if (parsed.voiceEngine === "system" && !parsed.voiceName) {
      parsed.voiceEngine = "neural";
      migrated = true;
    }
    writeLocalStorage(VOICE_MIGRATED_KEY, "1");
  }

  // Claude's listing no longer offers `default`; `opus` is the model it named.
  for (const key of ["modelName", "codeModel", "planModel", "summaryModel", "auxModel", "subagentModelWeak", "subagentModelMedium", "subagentModelStrong"] as const) {
    // A model key that is not text cannot name a model, so it resets to blank.
    if (key in parsed && typeof parsed[key] !== "string") {
      parsed[key] = "";
      migrated = true;
    }
    if (typeof parsed[key] === "string") parsed[key] = parsed[key].replace(/^(@claude(?:-\d+)?\/)default$/, "$1opus");
    // The ChatGPT backend refuses gpt-5.5 to plan accounts; Codex ranks gpt-6-astra first.
    if (typeof parsed[key] === "string") parsed[key] = parsed[key].replace(/^(@chatgpt(?:-\d+)?\/)gpt-5\.5$/, "$1gpt-6-astra");
    // OpenAI and DeepSeek shut these down, so a saved one would fail on every message.
    if (typeof parsed[key] === "string") parsed[key] = parsed[key].replace(/^(@openai(?:-\d+)?\/)gpt-5-mini$/, "$1gpt-6-luna");
    if (typeof parsed[key] === "string") parsed[key] = parsed[key].replace(/^(@deepseek(?:-\d+)?\/)deepseek-(?:chat|reasoner)$/, "$1deepseek-flash");
  }
  // Thinking modes are now effort levels. Old "low" meant thinking off, so it maps to off. A blob
  // with both keys keeps the new one, and an unreadable value reads as the default. The old mode
  // also seeds the new-chat default, so an upgrade does not jump the next chat to Max.
  const legacy = parsed as Record<string, unknown>;
  for (const [oldKey, newKey, defaultKey] of LEGACY_EFFORT_KEYS) {
    if (!(oldKey in legacy)) continue;
    const level = effortFromLegacy(legacy[oldKey]) ?? EFFORT_DEFAULT;
    if (!(newKey in legacy)) legacy[newKey] = level;
    if (!(defaultKey in legacy)) legacy[defaultKey] = level;
    delete legacy[oldKey];
    migrated = true;
  }
  for (const key of ["effort", "codeEffort", "defaultEffort", "codeDefaultEffort"] as const) {
    if (key in legacy && !isEffortLevel(legacy[key])) {
      legacy[key] = EFFORT_DEFAULT;
      migrated = true;
    }
  }
  // Max was every new chat's level without anyone choosing it. It becomes Auto once; a later choice sticks.
  if (!parsed.knowsAuto) {
    const followedLastPick = parsed.newChatStart === "last";
    for (const [currentKey, defaultKey] of [["effort", "defaultEffort"], ["codeEffort", "codeDefaultEffort"]] as const) {
      const neverSet = (legacy[defaultKey] ?? "max") === "max";
      if (neverSet && (legacy[currentKey] ?? "max") === "max") legacy[currentKey] = "auto";
      // Any other level in use was picked, so new chats go on with it, unless a fixed default was set for them.
      if (neverSet || followedLastPick) legacy[defaultKey] = legacy[currentKey] ?? legacy[defaultKey];
    }
    // Starting at the fixed level was the default too, so new chats now follow the last pick.
    parsed.newChatStart = "last";
    parsed.knowsAuto = true;
    migrated = true;
  }
  // Text size was Small, Medium or Large for chat text only. The old key stays for older builds.
  const legacySize = LEGACY_TEXT_SIZES[String((parsed as { fontSize?: unknown }).fontSize)];
  if (!("textSize" in parsed) && legacySize) {
    parsed.textSize = legacySize;
    migrated = true;
  }
  // The per-turn child cap was saved as 8 whether chosen or not, so 8 reads as never chosen and
  // becomes no limit. The old key stays for older builds; the new one's presence marks the move done.
  const oldTurnCap = (parsed as { subagentMaxPerTurn?: unknown }).subagentMaxPerTurn;
  if (!("subagentTurnLimit" in parsed) && typeof oldTurnCap === "number" && oldTurnCap !== 8) {
    parsed.subagentTurnLimit = oldTurnCap;
    migrated = true;
  }
  // Local replies are priced by their own base model now, so the "compare against" choice is gone.
  if ("referenceModel" in parsed) {
    delete (parsed as { referenceModel?: unknown }).referenceModel;
    migrated = true;
  }
  // Hooks are a list and a map now; a hand-edited value of another shape is dropped.
  if ("hooks" in parsed && !Array.isArray(parsed.hooks)) {
    delete parsed.hooks;
    migrated = true;
  }
  if ("hookTrust" in parsed && (typeof parsed.hookTrust !== "object" || parsed.hookTrust === null)) {
    delete parsed.hookTrust;
    migrated = true;
  }
  if ("savedPrompts" in parsed) parsed.savedPrompts = sanitizeSavedPrompts(parsed.savedPrompts);
  if ("favoriteModels" in parsed) {
    const favorites = sanitizeFavoriteModels(parsed.favoriteModels);
    if (JSON.stringify(favorites) !== JSON.stringify(parsed.favoriteModels)) migrated = true;
    parsed.favoriteModels = favorites;
  }
  if ("transcriptView" in parsed && !TRANSCRIPT_VIEWS.some((view) => view === parsed.transcriptView)) {
    delete parsed.transcriptView;
    migrated = true;
  }
  if ("openPanes" in parsed) parsed.openPanes = sanitizeOpenPanes(parsed.openPanes);
  if ("dockHidden" in parsed) parsed.dockHidden = parsed.dockHidden === true;
  if ("personas" in parsed) parsed.personas = sanitizePersonas(parsed.personas);
  // Earlier versions saved the speed line switched on without anyone asking for it.
  const resolved = parsed.metricsChosen
    ? ({ ...defaultSettings, ...parsed } as AppSettings)
    : ({ ...defaultSettings, ...parsed, showMetrics: false } as AppSettings);
  if (migrated) writeLocalStorage(SETTINGS_KEY, JSON.stringify(resolved));
  return resolved;
}

/** The database may be busy for a moment while the computer starts. */
const READ_AGAIN_AFTER_MS = 5000;

/** The settings object and everything that has to happen when it changes: saved in both places,
 * pushed to the main process, and applied to the document. */
/** `holdUpdates` keeps the updaters unscheduled while the first-run setup is showing: nothing may
 * reach the network before the user has chosen, and they choose on its Preferences step. */
export function useSettings(isSplashMode: boolean, holdUpdates = false) {
  const [settings, setSettings] = useState<AppSettings>(loadSettings);
  // localStorage is per origin and can be wiped, so an empty one is not a first run: sqlite is asked
  // first, and nothing is saved until it answers, or its copy would be overwritten with defaults.
  const [hydrated, setHydrated] = useState(() => !window.draggy?.db || windowCopy() !== null);
  // The database could not say what is saved. The defaults hold no permission rule and no hook, so the app opens on
  // them only when the person says so, and never saves them.
  const [unread, setUnread] = useState(false);
  const [openAnyway, setOpenAnyway] = useState(false);

  useEffect(() => {
    if (hydrated) return;
    let live = true;
    let again: ReturnType<typeof setTimeout> | undefined;
    const read = () =>
      storageBackend()
        .loadSettings()
        .then((stored) => {
          if (!live) return;
          if (stored) {
            restoreThemePacksBackup(stored.themePacks);
            writeLocalStorage(SETTINGS_KEY, JSON.stringify(stored));
            setSettings(loadSettings(stored));
          }
          setUnread(false);
          setHydrated(true);
        })
        .catch((error: unknown) => {
          if (!live) return;
          logSwallow("app", error, "nothing is saved, and they are read again");
          setUnread(true);
          again = setTimeout(() => void read(), READ_AGAIN_AFTER_MS);
        });
    void read();
    return () => {
      live = false;
      clearTimeout(again);
    };
  }, [hydrated]);

  /** Why the last change was not saved. Said once until a save works again, since every change saves. */
  const [saveProblem, setSaveProblem] = useState<string | null>(null);
  const saveFailing = useRef(false);
  const dismissSaveProblem = useCallback(() => setSaveProblem(null), []);
  const openOnDefaults = useCallback(() => setOpenAnyway(true), []);

  useEffect(() => {
    if (isSplashMode || !hydrated) return;

    // The window starts from its own copy and Rust reads the database, so both have to take the change.
    const backup = { ...settings, themePacks: exportThemePacksBackup() };
    const keptHere = writeLocalStorage(SETTINGS_KEY, JSON.stringify(settings));
    storageBackend()
      .saveSettings(backup)
      .then(() => {
        requireLocalWrite(keptHere);
        saveFailing.current = false;
        setSaveProblem(null);
      })
      .catch((error: unknown) => {
        const reason = error instanceof Error ? error.message : String(error);
        logRendererEvent("storage", "ERROR", "settings not saved", { reason });
        if (!saveFailing.current) setSaveProblem(reason);
        saveFailing.current = true;
      });
  }, [settings, isSplashMode, hydrated]);

  useEffect(() => {
    window.draggy
      ?.setSearchConfig({ searchProvider: settings.searchProvider })
      .catch(swallowed("app", "the main process already logged this call"));
  }, [settings.searchProvider]);

  // Like the updater, the price refresh is the main process's to schedule. It is the only thing that
  // reaches the network for costs, so it waits for the first-run choice too.
  useEffect(() => {
    if (isSplashMode || holdUpdates || !hydrated) return;
    window.draggy?.pricing
      ?.configure({ automatic: settings.priceRefresh !== false })
      .catch(swallowed("app", "the main process already logged this call"));
  }, [settings.priceRefresh, isSplashMode, holdUpdates, hydrated]);

  // Costs are stored in dollars. The display currency and its rate are applied where they are shown.
  const displayCurrency = settings.displayCurrency;
  useEffect(() => {
    const pricing = window.draggy?.pricing;
    if (!pricing) return;
    let live = true;
    const load = () =>
      pricing
        .rates()
        .then((answer) => {
          if (live) setDisplayMoney(resolveDisplayMoney(displayCurrency, answer?.success ? answer.rates?.rates : null));
        })
        .catch(swallowed("app", "costs show in dollars without rates"));
    void load();
    // A refreshed table changes what replies cost; forget the cached one and pick the new rates up.
    const stop = pricing.onUpdated?.(() => {
      turnPricer.reset();
      void load();
    });
    return () => {
      live = false;
      if (typeof stop === "function") stop();
    };
  }, [displayCurrency]);

  // The image engine runs in the main process, which keeps no settings of its own.
  useEffect(() => {
    if (isSplashMode) return;
    window.draggy?.sd
      ?.configure({
        model: settings.imageModel.source === "local" ? settings.imageModel.model : "",
        resolution: settings.imageResolution,
        cloud: settings.imageModel.source === "cloud" ? { provider: settings.imageModel.provider ?? "", model: settings.imageModel.model } : null,
      })
      .catch(swallowed("app", "the main process already logged this call"));
  }, [settings.imageModel.source, settings.imageModel.provider, settings.imageModel.model, settings.imageResolution, isSplashMode]);

  // Matching the system means following it while the app is open, not just reading it once.
  useEffect(() => {
    const query = typeof window.matchMedia === "function" ? window.matchMedia(DARK_QUERY) : null;
    const choice = { theme: settings.theme, lightTheme: settings.lightTheme, darkTheme: settings.darkTheme };
    const apply = () => {
      paintAppearance(choice, settings.accent, query?.matches ?? true);
    };
    apply();
    if (settings.theme !== "system" || !query) return;
    query.addEventListener("change", apply);
    return () => query.removeEventListener("change", apply);
  }, [settings.theme, settings.lightTheme, settings.darkTheme, settings.accent]);

  useEffect(() => {
    document.documentElement.lang = settings.language;
    document.documentElement.dir = "ltr";

    document.documentElement.style.fontSize = rootFontSize(settings.textSize);
  }, [settings.textSize, settings.language]);

  const unreadNow = !unread ? null : openAnyway ? ("defaults" as const) : ("closed" as const);
  return [settings, setSettings, hydrated || openAnyway, saveProblem, dismissSaveProblem, unreadNow, openOnDefaults] as const;
}

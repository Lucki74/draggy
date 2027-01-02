import { chooseChannel } from "./toolChannel";
import { getModelInfo, hasCapability, knownCapability, needsTextModeTools, recalledCapabilities } from "../llama";
import { colibriEngine, thinkingAllowed, toolLoopLimit } from "../slowMode";
import { loadProjectMemory } from "../project/load";
import type { ProjectMemory } from "../project/memory";
import { loadSkills } from "../skills/skills";
import { translations } from "../translations";
import { isRemote } from "../ai/providers";
import { auxModelFor } from "../ai/auxEngine";
import { errorPage } from "../ai/engineErrors";
import { sanitizeHookEntries, type HookEntry } from "./hooks";
import { turnProjectHooks } from "./projectHooks";
import { loadProjectMemories, loadUserMemories, type Memory } from "../project/autoMemory";
import { filesWindow, loadProjectFiles, type ProjectFiles } from "../project/projectFiles";
import type { ToolEnvironment } from "../tools/registry";
import type { AppSettings, InstalledSkill, PermissionMode, PermissionRule, TurnSettings } from "../types";
import type { SamplingValues } from "../ai/sampling";

/** How the renderer's probe found the model: `ModelProfile` of the Rust loop. */
export interface CoreModelProfile {
  toolAccess: "native" | "text" | "unavailable";
  /** Null while nobody knows. */
  canThink: boolean | null;
  efforts: string[] | null;
  thinkingAllowed: boolean;
  nativeVision: boolean;
  promptProfile: "compact" | "full";
  sceneExample: boolean;
  loopLimit: number | null;
  maxContext: number | null;
  fixedContext: number | "max" | null;
  constrainedToolCalls: boolean;
  colibri: boolean;
}

/** The hooks a Rust turn runs: the user's, then the project's when its file is the one the user trusted. */
export interface CoreHookSet {
  user: HookEntry[];
  project: HookEntry[];
  /** The project file has entries but is not the one the user trusted. */
  untrusted: boolean;
  /** Why a trusted project file is not a hooks file, which blocks every tool call. */
  unreadable: string | null;
  /** Why the project file could not be read at all. */
  loadError: string | null;
}

/** What a Rust turn still takes from the window: `TurnSetup` of `src-tauri/src/ipc/agent.rs`. Rust holds the chat,
 * its messages, its notes and its plan. */
export interface CoreTurnSetup {
  workspaceId: string;
  correlationId?: string;
  model: string;
  profile: CoreModelProfile;
  settings: Pick<
    AppSettings,
    | "effort"
    | "allowMaxInChat"
    | "webMode"
    | "customInstructions"
    | "browserActions"
    | "subagents"
    | "subagentConcurrency"
    | "subagentTurnLimit"
    | "subagentWorktrees"
    | "subagentModelWeak"
    | "subagentModelMedium"
    | "subagentModelStrong"
    | "smartApprovals"
  > & { noLimits: boolean; sampling?: SamplingValues; projectInstructions?: string };
  environment: ToolEnvironment;
  permission: { mode: PermissionMode; grants?: { tool: string; target?: string }[]; rules?: PermissionRule[] } | null;
  contextBase: { tokens: number; chars: number } | null;
  memory: ProjectMemory | null;
  skills: InstalledSkill[];
  unattended: boolean;
  /** Every string of the user's language, by key; the Rust tools fall back to English for the rest. */
  strings: Record<string, string>;
  /** The docs' error page in the user's language, which a failure's message links to. */
  errorPage: string;
  date: string;
  now: string;
  /** The probe of each subagent tier model other than `model`, by name. */
  subagentProfiles: Record<string, CoreModelProfile>;
  hooks: CoreHookSet;
  /** The saved memories the prompt shows, null with memory off, which also leaves out save_memory. */
  autoMemory: { user: Memory[]; project: Memory[]; proactive: boolean } | null;
  /** The files kept with the chat's project in Chat. */
  projectFiles: ProjectFiles | null;
}

export interface SetupInput {
  model: string;
  settings: TurnSettings;
  environment: ToolEnvironment;
  permission: CoreTurnSetup["permission"];
  workspaceId: string;
  correlationId?: string;
  contextBase: CoreTurnSetup["contextBase"];
  unattended: boolean;
  /** The chat has No limits on. */
  noLimits: boolean;
  sampling?: SamplingValues;
  t: (key: string) => string;
}

/** What the Rust loop starts from. The renderer knows the model's probe, the project's memory and the skills on the
 * shelf; the tools, their registry and the prompt are worked out in Rust. */
export async function turnSetup(input: SetupInput): Promise<CoreTurnSetup> {
  const { model, settings, environment, workspaceId } = input;
  const probing = modelProfile(model, settings);
  const [profile, subagentProfiles, memory, skills, hooks, autoMemory, projectFiles] = await Promise.all([
    probing,
    tierProfiles(model, settings),
    environment.hasFolder && environment.projectRoot && workspaceId ? loadProjectMemory(workspaceId, environment.projectRoot) : null,
    environment.hasSkills ? loadSkills(workspaceId || "default", environment.hasFolder ? "code" : "chat") : [],
    hookSet(workspaceId, settings),
    memories(workspaceId, environment, settings),
    loadProjectFiles(workspaceId, Boolean(environment.hasFolder), async () => {
      const { maxContext, fixedContext } = await probing;
      return filesWindow(model, maxContext, fixedContext);
    }),
  ]);
  const clock = new Date();
  return {
    workspaceId,
    correlationId: input.correlationId,
    model,
    profile,
    settings: {
      effort: settings.effort,
      allowMaxInChat: settings.allowMaxInChat,
      webMode: settings.webMode,
      customInstructions: settings.customInstructions,
      projectInstructions: settings.projectInstructions,
      browserActions: settings.browserActions,
      subagents: settings.subagents,
      subagentConcurrency: settings.subagentConcurrency,
      subagentTurnLimit: settings.subagentTurnLimit,
      subagentWorktrees: settings.subagentWorktrees,
      subagentModelWeak: settings.subagentModelWeak || auxModelFor(settings, model) || "",
      subagentModelMedium: settings.subagentModelMedium,
      subagentModelStrong: settings.subagentModelStrong,
      smartApprovals: settings.smartApprovals,
      noLimits: input.noLimits,
      sampling: input.sampling,
    },
    environment,
    permission: input.permission,
    contextBase: input.contextBase,
    memory,
    skills,
    unattended: input.unattended,
    strings: Object.fromEntries(Object.keys(translations.en).map((key) => [key, input.t(key)])),
    errorPage: errorPage(settings.language),
    date: clock.toLocaleDateString(),
    now: clock.toLocaleTimeString(),
    subagentProfiles,
    hooks,
    autoMemory,
    projectFiles,
  };
}

/** Both scopes' memories, read as the web loop reads them, so build 19's notes are carried over before the turn can
 * save. Null with memory off. */
async function memories(workspaceId: string, environment: ToolEnvironment, settings: AppSettings): Promise<CoreTurnSetup["autoMemory"]> {
  if (settings.memoryEnabled === false) return null;
  const user = await loadUserMemories();
  const project = environment.hasFolder && environment.projectRoot && workspaceId ? await loadProjectMemories(workspaceId) : [];
  return { user, project, proactive: settings.memoryProactive !== false };
}

/** The turn's hooks as the web loop's runner reads them, the project file read once as the turn starts. */
async function hookSet(workspaceId: string, settings: AppSettings): Promise<CoreHookSet> {
  const user = sanitizeHookEntries(settings.hooks);
  try {
    const project = await turnProjectHooks(workspaceId, settings.hookTrust[workspaceId]);
    return { user, project: project.entries, untrusted: project.untrusted, unreadable: project.unreadable, loadError: null };
  } catch (error) {
    return { user, project: [], untrusted: false, unreadable: null, loadError: error instanceof Error ? error.message : String(error) };
  }
}

/** `model` as the renderer's probe finds it. */
async function modelProfile(model: string, settings: AppSettings): Promise<CoreModelProfile> {
  const info = await getModelInfo(model);
  // A probe that failed proves nothing, so what the model said last time stands in, as in `prepareTurn`.
  const nativeTools = info ? !needsTextModeTools(info) : isRemote(model) || chooseChannel(await recalledCapabilities(model)) === "native";
  const { colibri, slow } = await colibriEngine(model);
  const loopLimit = toolLoopLimit(slow, Infinity);
  return {
    toolAccess: needsTextModeTools(info) ? "unavailable" : nativeTools ? "native" : "text",
    canThink: knownCapability(info, "thinking"),
    efforts: info?.efforts ?? null,
    thinkingAllowed: thinkingAllowed(slow, settings),
    nativeVision: hasCapability(info, "vision"),
    promptProfile: info?.promptProfile ?? "compact",
    sceneExample: info?.sceneExample === true,
    loopLimit: Number.isFinite(loopLimit) ? loopLimit : null,
    maxContext: info?.contextLength ?? null,
    fixedContext: settings.fixedContextSize ?? null,
    constrainedToolCalls: settings.constrainedToolCalls !== false,
    colibri,
  };
}

/** The probe of each tier model a child may run instead of `model`. A local one never runs, as `subagentModel` falls back. */
async function tierProfiles(model: string, settings: AppSettings): Promise<Record<string, CoreModelProfile>> {
  if (settings.subagents === false) return {};
  const tiers = new Set(
    [settings.subagentModelWeak, settings.subagentModelMedium, settings.subagentModelStrong]
      .map((tier) => tier?.trim() ?? "")
      .filter((tier) => tier && tier !== model && isRemote(tier)),
  );
  const probed = await Promise.all([...tiers].map(async (tier) => [tier, await modelProfile(tier, settings)] as const));
  return Object.fromEntries(probed);
}

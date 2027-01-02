import { DEFAULT_WORKSPACE_ID } from "../workspaces";
import type { SmartState } from "./riskModel";
import { NO_SANDBOX } from "./sandbox";
import type { AppSettings, ChatSession, PermissionMode, SandboxStatus, Workspace } from "../types";

// Chat and Code are two separate places: plain conversations on one side, project folders on the
// other. The mode decides which workspaces, tasks and screens the sidebar offers.

export type AppMode = "chat" | "code";

export const MODE_KEY = "draggy_mode";
export const LAST_PROJECT_KEY = "draggy_last_project";

/** A Mac until its sandbox VM is ready, which an Intel Mac never is: every command asks and runs on the computer. */
export const commandsOnTheMac = (status: SandboxStatus) => NO_SANDBOX && status.state !== "ready";

/** Smart says it lacks its model only once it is chosen: before that, choosing it offers the download. */
const smartHint = (smart: SmartState, chosen: boolean) =>
  ({ ready: "permissionSmartHint", missing: chosen ? "permissionSmartHintMissing" : "permissionSmartHint", loading: "permissionSmartHintLoading", off: "permissionSmartHintOff" })[smart];

/** How much a project may do on its own, most careful first. Labels and hints are translation keys. With commands on
 * the Mac, every command asks and runs on the computer, and the hints say so. */
export function permissionModes(
  onTheMac: boolean,
  smart: SmartState = onTheMac ? "off" : "ready",
  chosen?: PermissionMode,
): { id: PermissionMode; label: string; hint: string }[] {
  return [
    { id: "plan", label: "permissionPlan", hint: "permissionPlanHint" },
    { id: "ask", label: "permissionAsk", hint: onTheMac ? "permissionAskHintMac" : "permissionAskHint" },
    { id: "smart", label: "permissionSmart", hint: smartHint(smart, chosen === "smart") },
    { id: "turbo", label: "permissionTurbo", hint: onTheMac ? "permissionTurboHintMac" : "permissionTurboHint" },
    { id: "auto", label: "permissionAuto", hint: onTheMac ? "permissionAutoHintMac" : "permissionAutoHint" },
  ];
}

/** The row a mode shows as. Accept edits has none, and Smart is what it becomes. */
export const shownMode = (mode: PermissionMode): PermissionMode => (mode === "acceptEdits" ? "smart" : mode);

/** The question before switching to YOLO. */
export const yoloConfirm = (onTheMac: boolean) => (onTheMac ? "permissionYoloConfirmMac" : "permissionYoloConfirm");

export function isProject(workspace: Workspace | null | undefined): boolean {
  return Boolean(workspace && workspace.kind === "project" && workspace.rootPath);
}

/** A project in Chat, which has a name and no folder. Very old builds could leave an unnamed row, which is none. */
export function isChatProject(workspace: Workspace | null | undefined): boolean {
  return workspace?.kind === "chat" && workspace.id !== DEFAULT_WORKSPACE_ID && workspace.name.trim() !== "";
}

export function chatProjectsOf(workspaces: Workspace[]): Workspace[] {
  return workspaces.filter(isChatProject);
}

export function modeOf(workspace: Workspace | null | undefined): AppMode {
  return isProject(workspace) ? "code" : "chat";
}

export function projectsOf(workspaces: Workspace[]): Workspace[] {
  return workspaces.filter(isProject);
}

/** The mode a window opens in: the one it was left in, or the one its last workspace implies. */
export function initialMode(stored: string | null, activeId: string | null): AppMode {
  if (stored === "chat" || stored === "code") return stored;
  return activeId && activeId !== DEFAULT_WORKSPACE_ID ? "code" : "chat";
}

/** Where switching to a mode lands: the chat workspace, or the last project (else the first). Until the projects are
 * `listed`, the last one is taken at its word. */
export function workspaceForMode(
  mode: AppMode,
  workspaces: Workspace[],
  lastProjectId: string | null,
  listed: boolean,
): string | null {
  if (mode === "chat") return DEFAULT_WORKSPACE_ID;
  if (!listed) return lastProjectId;

  const projects = projectsOf(workspaces);
  return projects.find((one) => one.id === lastProjectId)?.id ?? projects[0]?.id ?? null;
}

/** The workspace a conversation lives in, for opening it from outside its own list. */
export function workspaceOfChat(sessions: ChatSession[], chatId: string): string {
  return sessions.find((one) => one.id === chatId)?.workspaceId || DEFAULT_WORKSPACE_ID;
}

// The composer settings each side keeps for itself, so a toggle in Code leaves Chat as it was.
const CODE_KEYS = {
  modelName: "codeModel",
  customInstructions: "codeInstructions",
  effort: "codeEffort",
  defaultEffort: "codeDefaultEffort",
  webMode: "codeWebMode",
} as const satisfies Partial<Record<keyof AppSettings, keyof AppSettings>>;

/** The settings a mode runs with: Code reads its own model, instructions, effort and web. */
export function settingsForMode(settings: AppSettings, mode: AppMode): AppSettings {
  if (mode === "chat") return settings;

  return {
    ...settings,
    // An unset code model follows the chat one rather than meaning no model.
    modelName: settings.codeModel || settings.modelName,
    customInstructions: settings.codeInstructions ?? [],
    effort: settings.codeEffort ?? settings.effort,
    defaultEffort: settings.codeDefaultEffort ?? settings.defaultEffort,
    webMode: settings.codeWebMode ?? settings.webMode,
  };
}

/** A change made from one mode, written to that mode's own fields. */
export function patchForMode(mode: AppMode, patch: Partial<AppSettings>): Partial<AppSettings> {
  if (mode === "chat") return patch;

  const mapped: Partial<AppSettings> = {};
  for (const [key, value] of Object.entries(patch)) {
    const target = CODE_KEYS[key as keyof typeof CODE_KEYS] ?? key;
    (mapped as Record<string, unknown>)[target] = value;
  }
  return mapped;
}

/** Running tasks that belong to this mode, so a chat never shows project work and the reverse. */
export function runningInMode(
  running: string[],
  sessions: ChatSession[],
  workspaces: Workspace[],
  mode: AppMode,
): string[] {
  return running.filter((chatId) => {
    const workspace = workspaces.find((one) => one.id === workspaceOfChat(sessions, chatId));
    return modeOf(workspace) === mode;
  });
}

import { generateId } from "./utils";
import type { AppSettings, ChatSession, Workspace } from "./types";
import { effortFromLegacy, isEffortLevel } from "./ai/effort";

/** A workspace is a plain chat or a folder the model may work in. Settings have two layers, the
 * app's and the workspace's, combined here. */

/** Matches `DEFAULT_WORKSPACE_ID` in the Rust storage layer. */
export const DEFAULT_WORKSPACE_ID = "default";

/** Stood in for the real row until the main process answers, and in tests. */
export function fallbackWorkspace(): Workspace {
  return {
    id: DEFAULT_WORKSPACE_ID,
    name: "",
    kind: "chat",
    rootPath: null,
    // Turbo keeps a chat's commands in the sandbox, and asks first where there is none.
    permissionMode: "turbo",
    settings: {},
    grants: [],
    createdAt: 0,
    updatedAt: 0,
  };
}

/** The permission mode a workspace runs under. Chats are always turbo; only folders choose. */
export function permissionModeOf(workspace: Workspace): Workspace["permissionMode"] {
  return workspace.kind === "project" && workspace.rootPath ? workspace.permissionMode : "turbo";
}

export function createProject(name: string, rootPath: string): Workspace {
  const now = Date.now();

  return {
    id: generateId(),
    name: name.trim() || folderName(rootPath),
    kind: "project",
    rootPath,
    // Editing inside the folder the user chose is the point of a project. What
    // happens outside it, and anything destructive, is still asked about.
    permissionMode: "acceptEdits",
    settings: {},
    grants: [],
    createdAt: now,
    updatedAt: now,
  };
}

/** A project in Chat: a name to keep chats under, with no folder. */
export function createChatProject(name: string): Workspace {
  const now = Date.now();
  return { ...fallbackWorkspace(), id: generateId(), name: name.trim(), createdAt: now, updatedAt: now };
}

/** The last segment of a path, whichever separator the platform uses. */
export function folderName(rootPath: string): string {
  const parts = rootPath.split(/[\\/]+/).filter(Boolean);
  return parts[parts.length - 1] || rootPath;
}

export function isDefault(workspace: Workspace | null | undefined): boolean {
  return !workspace || workspace.id === DEFAULT_WORKSPACE_ID;
}

export function workspaceIdOf(session: ChatSession): string {
  return session.workspaceId || DEFAULT_WORKSPACE_ID;
}

export function sessionsIn(
  sessions: ChatSession[],
  workspaceId: string,
): ChatSession[] {
  return sessions.filter((session) => workspaceIdOf(session) === workspaceId);
}

/** The settings a turn runs with. Overrides are checked, not spread: they come from database JSON,
 * and a workspace cannot change theme or updates. */
export function resolveSettings(
  global: AppSettings,
  workspace: Workspace | null | undefined,
): AppSettings {
  const overrides = workspace?.settings;
  if (!overrides || Object.keys(overrides).length === 0) return global;

  const resolved: AppSettings = { ...global };

  // An empty model name means "whatever the app is running", not "no model".
  if (typeof overrides.modelName === "string" && overrides.modelName) {
    resolved.modelName = overrides.modelName;
  }

  if (Array.isArray(overrides.customInstructions)) {
    resolved.customInstructions = overrides.customInstructions;
  }

  // A workspace saved before the effort levels still carries a thinking mode.
  const legacyEffort = effortFromLegacy((overrides as { thinkingMode?: unknown }).thinkingMode);
  if (isEffortLevel(overrides.effort)) resolved.effort = overrides.effort;
  else if (legacyEffort) resolved.effort = legacyEffort;
  if (overrides.webMode) resolved.webMode = overrides.webMode;

  if (typeof overrides.libraryEnabled === "boolean") {
    resolved.libraryEnabled = overrides.libraryEnabled;
  }

  return resolved;
}

/** What the interface calls it. The default workspace has no name of its own. */
export function workspaceLabel(
  workspace: Workspace | null | undefined,
  t: (key: string) => string,
): string {
  if (isDefault(workspace)) return t("defaultWorkspace");
  return workspace?.name || t("untitledProject");
}

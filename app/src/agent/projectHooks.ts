/** Project hooks from `.draggy/hooks.json`. They run only when the user trusted that file's exact text. */

import { logSwallow } from "../logger";
import { HOOKS_NOT_AN_OBJECT, hookFileDigest, isProjectHooksTrusted, NOT_AN_OBJECT, parseHooksConfig, type HookEntry } from "./hooks";

export const PROJECT_HOOKS_PATH = ".draggy/hooks.json";

export interface ProjectHooks {
  /** SHA-256 of the file text, or null when there is no readable file. */
  digest: string | null;
  entries: HookEntry[];
  errors: string[];
  /** Whether the entries may run: the file's digest matches the one the user trusted. */
  trusted: boolean;
  /** Why the file is not a hooks config, when the user trusted hooks in this project before: its guards are missing. */
  unreadable: string | null;
}

const NONE: ProjectHooks = { digest: null, entries: [], errors: [], trusted: false, unreadable: null };

/** Reads the project file. A file that cannot be read means no project hooks: removing it is how a user turns them off. */
export async function loadProjectHooks(workspaceId: string, trustedDigest: string | undefined): Promise<ProjectHooks> {
  const api = window.draggy?.files;
  if (!workspaceId || !api) return NONE;
  let text: string;
  try {
    const result = await api.read(workspaceId, PROJECT_HOOKS_PATH);
    if (!result.success || typeof result.text !== "string") return NONE;
    text = result.text;
  } catch (error) {
    logSwallow("agent", error, "project hooks file unreadable");
    return NONE;
  }
  const digest = await hookFileDigest(text);
  const parsed = parseJson(text);
  if (parsed.error) return { digest, entries: [], errors: [parsed.error], trusted: false, unreadable: trustedDigest ? parsed.error : null };
  const { hooks, errors } = parseHooksConfig(parsed.value);
  const broken = errors.find((error) => error === NOT_AN_OBJECT || error === HOOKS_NOT_AN_OBJECT);
  const unreadable = broken && trustedDigest ? broken : null;
  return { digest, entries: hooks, errors, trusted: isProjectHooksTrusted(trustedDigest, digest), unreadable };
}

/** The project hooks a turn may run: the entries only when the file is the one the user trusted, and whether the chat
 * should hear that a file with entries was skipped. */
export async function turnProjectHooks(
  workspaceId: string,
  trustedDigest: string | undefined,
): Promise<{ entries: HookEntry[]; untrusted: boolean; unreadable: string | null }> {
  const project = await loadProjectHooks(workspaceId, trustedDigest);
  return {
    entries: project.trusted ? project.entries : [],
    untrusted: !project.trusted && project.entries.length > 0,
    unreadable: project.unreadable,
  };
}

/** A task starts with the hooks trust of its project: its copy of the file runs only while it is the text trusted there. */
export function trustForTask(hookTrust: Record<string, string>, projectId: string, taskId: string): Record<string, string> {
  const digest = hookTrust[projectId];
  return digest ? { ...hookTrust, [taskId]: digest } : hookTrust;
}

function parseJson(text: string): { value: unknown; error?: string } {
  try {
    return { value: JSON.parse(text) };
  } catch (error) {
    return { value: null, error: error instanceof Error ? error.message : String(error) };
  }
}

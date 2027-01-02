import { MEMORY_NAMES, initialMemory } from "./memory";
import type { ProjectScan } from "./memory";
import { safeJsonParse } from "../utils";
import { logRendererEvent, swallowed } from "../logger";

/** What `/init` reads: the top of the folder and package.json. Nothing deeper, since a quick draft
 * the user corrects beats a slow one. */
export async function scanProject(
  workspaceId: string,
  root: string,
  name: string,
): Promise<ProjectScan> {
  const api = window.draggy?.files;
  const startedAt = performance.now();

  const listing = await api?.list(workspaceId, ".").catch(swallowed("project", "the main process already logged this call"));

  const entries = (listing?.entries ?? []).map((entry) => ({
    name: entry.name,
    isDirectory: entry.isDirectory,
  }));

  const hasPackage = entries.some((entry) => entry.name === "package.json");

  const read = hasPackage
    ? await api?.read(workspaceId, "package.json").catch(swallowed("project", "the main process already logged this call"))
    : undefined;

  const packageJson = read?.success
    ? safeJsonParse<ProjectScan["packageJson"]>(read.text ?? "")
    : null;

  logRendererEvent("renderer.project", "DEBUG", "project scanned", {
    entries: entries.length,
    hasPackageJson: packageJson !== null && packageJson !== undefined,
    durMs: Math.round(performance.now() - startedAt),
  }, null);
  return { name: name || root, entries, packageJson: packageJson ?? null };
}

export interface InitializedMemory {
  /** The instructions file's own name. */
  name: string;
  /** Its full path. */
  path: string;
  /** False when the project had it already, and it was left alone. */
  created: boolean;
}

const wordsOf = (failure: unknown) => ({
  success: false as const,
  error: failure instanceof Error ? failure.message : String(failure),
});

/** What `/init` does: writes a draft to AGENTS.md in a project that has no instructions file. */
export async function initProjectMemory(
  workspaceId: string,
  root: string,
  projectName: string,
): Promise<({ success: true } & InitializedMemory) | { success: false; name: string; error: string }> {
  const files = window.draggy?.files;
  const draft = initialMemory(await scanProject(workspaceId, root, projectName));

  // Only a plain "not there" frees the name: a write replaces whatever it finds, an unreadable file too.
  for (const name of MEMORY_NAMES) {
    const found = await files?.read(workspaceId, name).catch(wordsOf);
    if (found?.success) return { success: true, name, path: found.path ?? name, created: false };
    if (found?.error !== `There is no ${name}.`) return { success: false, name, error: found?.error ?? "" };
  }

  const name = MEMORY_NAMES[0];
  const written = await files?.write(workspaceId, name, draft).catch(wordsOf);
  if (!written?.success) return { success: false, name, error: written?.error ?? "" };
  return { success: true, name, path: written.path ?? name, created: true };
}

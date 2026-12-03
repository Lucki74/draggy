import { createContext } from "react";

/** Opens a project file in the canvas. Absent outside a project, where files open in their own app. */
export const OpenFileContext = createContext<((path: string) => void) | null>(null);

/** The open project folder, so steps can show paths from it. Absent outside a project. */
export const ProjectRootContext = createContext<string | null>(null);

type OpenFileAnswer = Awaited<ReturnType<NonNullable<Window["draggy"]>["openFile"]>>;

/** Opens a file in its own program, in the active project when no workspace is named. A failure shows as a notice. */
export const OpenOutsideContext = createContext<(path: string, workspaceId?: string) => void>((path, workspaceId) => {
  void window.draggy?.openFile?.(path, workspaceId);
});

const PROBLEM_KEYS = {
  missing: "openFileMissing",
  refused: "openFileRefused",
  notFile: "openFileNotFile",
  failed: "openFileFailed",
} as const;

/** The notice for an Open that did nothing. It names only the file, cleaned, since the model chose the path. */
export function openFileProblem(t: (key: string) => string, path: string, answer: OpenFileAnswer | undefined): string | null {
  if (!answer || answer.success) return null;
  return t(PROBLEM_KEYS[answer.reason] ?? "openFileFailed").replace("{name}", () => shownName(path));
}

function shownName(path: string): string {
  // Control, direction and line-break marks could make a name read as another one.
  const name = (path.split(/[\\/]/).pop() ?? "").replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu, "");
  const chars = Array.from(name);
  return chars.length > 80 ? `${chars.slice(0, 79).join("")}…` : name;
}

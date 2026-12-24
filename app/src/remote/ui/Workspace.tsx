import { useMemo, useState } from "react";
import { Changes } from "./Changes";
import { Files } from "./Files";
import { RemoteTerminal } from "./RemoteTerminal";
import type { ProjectGit } from "./useGit";
import { MOUSE, useMedia } from "./useScreen";

export type Panel = "changes" | "files" | "terminal";

interface WorkspaceProps {
  workspaceId: string;
  git: ProjectGit;
  /** Null keeps the shell running behind the session. */
  panel: Panel | null;
}

/** The project beside or behind the session: what changed, its files and a shell. */
export function Workspace({ workspaceId, git, panel }: WorkspaceProps) {
  const touch = !useMedia(MOUSE);
  const [started, setStarted] = useState(panel === "terminal");
  if (panel === "terminal" && !started) setStarted(true);
  const edited = useMemo(() => new Set(git.status?.files.map((file) => file.path)), [git.status]);
  return (
    <>
      {panel === "changes" && <Changes workspaceId={workspaceId} status={git.status} failed={git.failed} revision={git.revision} onRefresh={git.refresh} />}
      {panel === "files" && <Files workspaceId={workspaceId} edited={edited} revision={git.revision} />}
      {started && <RemoteTerminal workspaceId={workspaceId} shown={panel === "terminal"} touch={touch} />}
    </>
  );
}

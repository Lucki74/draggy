import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { RemoteGitStatus } from "../protocol";
import { useRemoteTools } from "./remoteContext";

export interface ProjectGit {
  status: RemoteGitStatus | null;
  failed: boolean;
  /** Counts the answers, so open files and diffs know when to read again. */
  revision: number;
  refresh: () => void;
}

/** The project's git status, read again when an answer ends and when the person comes back to the page. */
export function useGit(workspaceId: string | null, running: boolean): ProjectGit {
  const { connection, fail } = useRemoteTools();
  const [held, setHeld] = useState<{ workspaceId: string; status: RemoteGitStatus; revision: number } | null>(null);

  const [failedId, setFailedId] = useState<string | null>(null);
  const asked = useRef(0);

  const refresh = useCallback(() => {
    // An answer about the project before this one, or an older read, must not replace a newer one.
    const turn = ++asked.current;
    if (!workspaceId || connection.status !== "connected") return;
    connection
      .call("git.status", { workspaceId })
      .then((status) => {
        if (turn !== asked.current) return;
        setHeld((last) => ({ workspaceId, status, revision: (last?.revision ?? 0) + 1 }));
        setFailedId(null);
      })
      .catch((error: unknown) => {
        if (turn !== asked.current) return;
        setFailedId(workspaceId);
        fail(error);
      });
  }, [connection, workspaceId, fail]);

  useEffect(refresh, [refresh, running]);
  useEffect(() => {
    const onShow = () => document.visibilityState === "visible" && refresh();
    const stop = connection.onStatus(onShow);
    document.addEventListener("visibilitychange", onShow);
    return () => {
      stop();
      document.removeEventListener("visibilitychange", onShow);
    };
  }, [connection, refresh]);

  const current = held?.workspaceId === workspaceId ? held : null;
  const failed = failedId !== null && failedId === workspaceId;
  // The same one until something changed: whoever reads files or diffs by it reads them again for a new one.
  return useMemo(() => ({ status: current?.status ?? null, failed, revision: current?.revision ?? 0, refresh }), [current, failed, refresh]);
}

/** Hands the git status to what is drawn inside, for a screen that stands above the remote tools itself. */
export function WithGit({ workspaceId, running, children }: { workspaceId: string | null; running: boolean; children: (git: ProjectGit) => ReactNode }) {
  return children(useGit(workspaceId, running));
}

/** Research runs the app was closed or failed during, which the user can resume or discard. */
import { useCallback, useEffect, useState } from "react";
import { swallowed } from "../logger";
import type { RunSummary } from "./library";

const swallowedCall = swallowed("research", "the main process already logged this call");

/** The interrupted runs, fetched again when a run changes or `when` does, such as when a turn ends. */
export function useResumableResearch(when?: unknown): { runs: RunSummary[]; discard: (runId: string) => void } {
  const [runs, setRuns] = useState<RunSummary[]>([]);

  const refresh = useCallback(() => {
    window.draggy?.research
      ?.resumable()
      .then((result) => setRuns((result?.runs ?? []).filter((run) => run.status !== "planning")))
      .catch(swallowedCall);
  }, []);

  useEffect(refresh, [refresh, when]);
  useEffect(
    () =>
      window.draggy?.research?.onRunUpdated((event) => {
        if (event.status === "done" || event.status === "cancelled") refresh();
      }),
    [refresh],
  );

  // Cancelling keeps the run's notes in the library as a cancelled run; the push it sends refreshes the list.
  const discard = useCallback(
    (runId: string) => {
      setRuns((current) => current.filter((run) => run.id !== runId));
      window.draggy?.research?.session
        .cancel(runId)
        .then(refresh)
        .catch(swallowedCall);
    },
    [refresh],
  );

  return { runs, discard };
}

import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import type { ImageEngineStatus } from "../types";
import { swallowed } from "../logger";

const EMPTY: ImageEngineStatus = {
  success: false,
  installed: false,
  runner: null,
  runners: [],
  defaultRunner: null,
  model: "",
  models: [],
  ready: false,
};

type SetupResult = Awaited<ReturnType<NonNullable<NonNullable<Window["draggy"]>["sd"]>["setupEngine"]>>;

let setupStarted = false;
/** The setup that failed in this run of the app. One screen starts it and another shows it, so it is kept here. */
let setupFailure: SetupResult | null = null;
const watchers = new Set<() => void>();

function watchSetup(changed: () => void): () => void {
  watchers.add(changed);
  return () => watchers.delete(changed);
}

function setupEnded(result: SetupResult | undefined): void {
  setupFailure = result && !result.success ? result : null;
  watchers.forEach((changed) => changed());
}

/** Whether images can be made, read again after anything that could change it: a download, an install, a job. */
export function useImageEngine(refreshKey?: unknown): ImageEngineStatus & { refresh: () => void; setupFailure: SetupResult | null } {
  const [status, setStatus] = useState<ImageEngineStatus>(EMPTY);
  const failure = useSyncExternalStore(watchSetup, () => setupFailure);

  const refresh = useCallback(() => {
    const api = window.draggy?.sd;
    if (!api) return;
    api
      .status()
      .then((next) => {
        if (next?.success) setStatus(next);
      })
      .catch(swallowed("images", "the main process already logged this call"));
  }, []);

  useEffect(refresh, [refresh, refreshKey]);

  // With an image model on disk the engine is installed, or switched to this machine's best build, without asking.
  const wantsEngine =
    status.success &&
    status.runners.length > 0 &&
    status.models.some((entry) => entry.installed) &&
    (!status.installed || (Boolean(status.defaultRunner) && status.runner !== status.defaultRunner));
  useEffect(() => {
    const api = window.draggy?.sd;
    if (!wantsEngine || !api || setupStarted) return;
    setupStarted = true;
    void api
      .setupEngine()
      .then(setupEnded)
      .catch(swallowed("images", "the main process already logged this call"))
      .then(refresh);
  }, [wantsEngine, refresh]);

  useEffect(() => {
    const api = window.draggy?.sd;
    if (!api) return;
    return api.onProgress((progress) => {
      if (progress.status === "model-done" || progress.status === "done" || progress.status === "configured") refresh();
    });
  }, [refresh]);

  return { ...status, refresh, setupFailure: failure };
}

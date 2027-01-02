import { useEffect, useState, useSyncExternalStore } from "react";
import { swallowed } from "../logger";
import type { UpdaterState } from "../types";

/** "Later" puts one version off until Draggy restarts, under Updates in Settings and in the title bar alike. */
let laterVersion: string | null = null;
const listeners = new Set<() => void>();

export function putOff(version: string | null): void {
  laterVersion = version;
  for (const listener of listeners) listener();
}

export function useLaterVersion(): string | null {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    () => laterVersion,
  );
}

/** The app update the title bar points at: found and not put off. The local engine's builds are not one. */
export function useUpdateOffer(): string | null {
  const [state, setState] = useState<UpdaterState | null>(null);
  const later = useLaterVersion();
  useEffect(() => {
    const updater = window.draggy?.updater;
    if (!updater) return;
    updater.state().then(setState).catch(swallowed("app", "the main process already logged this call"));
    return updater.onState(setState);
  }, []);
  const version = state?.status === "available" ? state.version : null;
  return version && version !== later ? version : null;
}

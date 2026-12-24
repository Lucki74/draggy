import { useSyncExternalStore } from "react";
import { engineFileName } from "../llama";
import { createTimeLeft, type TimeLeft } from "../timeLeft";

/** What the app says about a model start, as `LoadStages` in core/crates/engine sends it. */
export interface ModelLoadEvent {
  /** The file name of the model being started. */
  model: string;
  stage:
    /** The engine itself is installed first: these are `InstallPhase` in core/crates/engine. */
    | "preparing"
    | "downloading"
    | "verifying"
    | "extracting"
    | "starting"
    | "loading"
    | "readying"
    | "ended";
  /** How much of this stage is done, only when the engine or the download measured it. */
  percent?: number;
  /** Why a model that was running before is started again. */
  cause?: "replaces" | "larger-context" | "smaller-context" | "engine-stopped" | "without-projector" | "without-draft";
  /** The file name of the model this one takes the place of. */
  previous?: string;
}

export interface ModelLoad extends ModelLoadEvent {
  timeLeft: TimeLeft;
}

let current: ModelLoad | null = null;
const listeners = new Set<() => void>();

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

function receive(event: ModelLoadEvent) {
  if (event.stage === "ended") {
    // The end of a start that another model already took over from says nothing about that model.
    if (current?.model !== event.model) return;
    current = null;
  } else {
    const samePhase = current?.model === event.model && current.stage === event.stage;
    const timeLeft = samePhase && current ? current.timeLeft : createTimeLeft();
    if (event.percent !== undefined) timeLeft.sample(event.percent, 100);
    current = { ...event, timeLeft };
  }
  for (const listener of listeners) listener();
}

/** Follows model starts from here on, so a chat opened in the middle of one knows where it is. */
export function watchModelLoads(): () => void {
  const stop = window.draggy?.gguf?.onStage?.(receive);
  return () => {
    stop?.();
    current = null;
  };
}

/** Where the start of this model is, or null when none is known. */
export function useModelLoad(model: string | undefined): ModelLoad | null {
  const load = useSyncExternalStore(subscribe, () => current);
  return load && model && load.model === engineFileName(model) ? load : null;
}

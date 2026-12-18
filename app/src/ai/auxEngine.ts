import { AUX_PREFIX, isRemote } from "./providers";
import { swallowed } from "../logger";
import type { AppSettings } from "../types";

/** Where the auxiliary model runs beside the main one. `cloud` means it fits nowhere. */
export type AuxPlacement = "gpu" | "cpu" | "cloud";

/** What `aux:route` reports: the placement, and both models' memory against the machine's, in GB. */
export interface AuxRoute {
  placement: AuxPlacement | null;
  mainGb?: number | null;
  auxGb?: number;
  ramGb?: number;
  vramGb?: number;
  running?: boolean;
}

type AuxSettings = Partial<Pick<AppSettings, "auxModel" | "subagentModelWeak">>;

/** The model auxiliary jobs run on: the auxiliary engine, else the weak cloud tier when the auxiliary model fits
 * nowhere, else none, and the jobs stay on the main model. Mirrors `aux_job_model` in core/crates/agent. */
export function auxJobModel(auxModel: string, placement: AuxPlacement | null, weakTier: string, active: string): string | null {
  const file = auxModel.trim();
  const bare = (model: string) => model.replace(/^gguf:/i, "");
  if (!file || bare(file) === bare(active)) return null;
  if (placement === "gpu" || placement === "cpu") return `${AUX_PREFIX}${file}`;
  const weak = weakTier.trim();
  return placement === "cloud" && isRemote(weak) ? weak : null;
}

let cached: { model: string; route: AuxRoute } | null = null;

/** Asks where the auxiliary model would run now and keeps the answer for `auxModelFor`. */
export async function refreshAuxRoute(auxModel: string | undefined): Promise<AuxRoute | null> {
  const model = auxModel?.trim() ?? "";
  const api = typeof window === "undefined" ? undefined : window.draggy?.aux;
  if (!model || !api) {
    cached = null;
    return null;
  }
  const route = await api.route(model).catch(swallowed("aux", "no route, the jobs stay on the main model", null));
  cached = route ? { model, route } : null;
  return route;
}

/** The last route asked for this model, if any. */
export function cachedAuxRoute(auxModel: string | undefined): AuxRoute | null {
  const model = auxModel?.trim() ?? "";
  return cached && cached.model === model ? cached.route : null;
}

/** The model auxiliary jobs run on with these settings, from the last route asked. */
export function auxModelFor(settings: AuxSettings, active: string): string | null {
  const placement = cachedAuxRoute(settings.auxModel)?.placement ?? null;
  return auxJobModel(settings.auxModel ?? "", placement, settings.subagentModelWeak ?? "", active);
}


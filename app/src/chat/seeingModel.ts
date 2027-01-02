import { useEffect, useState } from "react";
import { listAllModels, providerOf, type ModelGroup } from "../ai/providers";
import { describeLoadedModels, displayModelName, listInstalledModels, type InstalledModel, type LoadedModel } from "../llama";
import { canSee, selectableModels } from "../modelKinds";
import { onProvidersChange } from "../providers/useProviders";
import { swallowed } from "../logger";
import { describeMemoryLoad } from "../vram";
import type { SystemSpecs } from "../types";

/** The button must not change under the pointer, so nothing that answers later counts: such a provider
 * is left out, and without the computer's memory no model is ruled out. */
const LOOKUP_MS = 1500;

/** A model that can read a picture and needs nothing but the switch. */
export interface SeeingModel {
  name: string;
  label: string;
  /** Whose it is; absent for Draggy's own engine. */
  provider?: { label: string; type: string };
  /** The picture leaves this computer. */
  cloud: boolean;
}

/** Which model to offer first. Starred ones lead among equals. */
const RANK = { sameProvider: 0, loaded: 1, localServer: 2, installed: 3, cloud: 4 };

/** More than all the memory this computer has. A computer that does not report its memory rules nothing out. */
function tooLarge(entry: InstalledModel, specs: SystemSpecs | null): boolean {
  if (!specs?.ram) return false;
  const { vram, ram, unifiedMemory } = specs;
  return describeMemoryLoad({ modelBytes: entry.size, vramGB: vram, ramGB: ram, unifiedMemory }).tone === "red";
}

/** The best model to hand a picture to: the chat's own provider, the loaded model, a server on this
 * computer, an installed model that fits, and only then the cloud. */
export function pickSeeingModel(
  model: string,
  { installed, loaded, groups, specs }: { installed: InstalledModel[]; loaded: LoadedModel[]; groups: ModelGroup[]; specs: SystemSpecs | null },
  favorites: readonly string[] = [],
): SeeingModel | null {
  const current = providerOf(model);
  const local = selectableModels(installed)
    .filter((entry) => canSee(entry.capabilities))
    .map((entry) => ({ ...entry, running: loaded.some((running) => running.name === entry.name) }))
    .filter((entry) => entry.running || !tooLarge(entry, specs))
    .map((entry) => ({
      rank: entry.running ? RANK.loaded : RANK.installed,
      name: entry.name,
      label: displayModelName(entry.name),
      cloud: false,
    }));
  const remote = groups
    .filter((group) => group.ready)
    .flatMap((group) =>
      group.models
        .filter((entry) => canSee(entry.capabilities))
        .map((entry) => ({
          rank: group.instanceId === current ? RANK.sameProvider : entry.cloud ? RANK.cloud : RANK.localServer,
          name: entry.ref,
          label: entry.name || entry.id,
          provider: { label: group.label, type: group.type },
          cloud: entry.cloud,
        })),
    );
  const candidates = [...local, ...remote].filter((entry) => entry.name !== model);
  candidates.sort((a, b) => a.rank - b.rank || Number(favorites.includes(b.name)) - Number(favorites.includes(a.name)));
  if (candidates.length === 0) return null;
  const { rank: _rank, ...best } = candidates[0];
  return best;
}

async function lookUp(model: string, favorites?: readonly string[]): Promise<SeeingModel | null> {
  const inTime = <T,>(answer: Promise<T>, otherwise: T) =>
    Promise.race([answer, new Promise<T>((resolve) => setTimeout(resolve, LOOKUP_MS, otherwise))]);
  const specs = window.draggy?.getSystemSpecs?.().catch(swallowed("chat", "no model is ruled out by its size", null));
  const [installed, loaded, groups, machine] = await Promise.all([
    listInstalledModels(),
    describeLoadedModels(),
    inTime(listAllModels(), []),
    inTime(specs ?? Promise.resolve(null), null),
  ]);
  return pickSeeingModel(model, { installed, loaded, groups, specs: machine }, favorites);
}

/** The model to offer while `needed`; null when none is ready, undefined until that is known. */
export function useSeeingModel(needed: boolean, model: string, favorites?: readonly string[]): SeeingModel | null | undefined {
  const [found, setFound] = useState<{ model: string; best: SeeingModel | null }>();
  const starred = favorites?.join("\n");
  useEffect(() => {
    if (!needed) return;
    let live = true;
    const load = () =>
      void lookUp(model, starred?.split("\n"))
        .catch(swallowed("chat", "the button opens the model menu instead", null))
        .then((best) => live && setFound({ model, best }));
    load();
    const stop = onProvidersChange(load);
    return () => {
      live = false;
      stop();
    };
  }, [needed, model, starred]);
  return needed && found?.model === model ? found.best : undefined;
}

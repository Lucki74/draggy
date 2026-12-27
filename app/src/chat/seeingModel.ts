import { useEffect, useState } from "react";
import { listAllModels, providerOf, type ModelGroup } from "../ai/providers";
import { describeLoadedModels, displayModelName, listInstalledModels, type InstalledModel, type LoadedModel } from "../llama";
import { canSee, selectableModels } from "../modelKinds";
import { onProvidersChange } from "../providers/useProviders";
import { swallowed } from "../logger";

/** A provider that has not answered by now is left out, so the button never changes under the pointer. */
const LOOKUP_MS = 1500;

/** A model that can read a picture and would answer at once. */
export interface SeeingModel {
  name: string;
  label: string;
  /** Whose it is; absent for Draggy's own engine. */
  provider?: { label: string; type: string };
  /** The picture leaves this computer. */
  cloud: boolean;
}

/** The best model to hand a picture to: the provider this chat already uses, then the loaded model,
 * then a server on this computer, then the cloud. Starred ones lead among equals. */
export function pickSeeingModel(
  model: string,
  { installed, loaded, groups }: { installed: InstalledModel[]; loaded: LoadedModel[]; groups: ModelGroup[] },
  favorites: readonly string[] = [],
): SeeingModel | null {
  const current = providerOf(model);
  const local = selectableModels(installed)
    .filter((entry) => canSee(entry.capabilities) && loaded.some((running) => running.name === entry.name))
    .map((entry) => ({ rank: 1, name: entry.name, label: displayModelName(entry.name), cloud: false }));
  const remote = groups
    .filter((group) => group.ready)
    .flatMap((group) =>
      group.models
        .filter((entry) => canSee(entry.capabilities))
        .map((entry) => ({
          rank: group.instanceId === current ? 0 : entry.cloud ? 3 : 2,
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
  const late = new Promise<ModelGroup[]>((resolve) => setTimeout(resolve, LOOKUP_MS, []));
  const [installed, loaded, groups] = await Promise.all([
    listInstalledModels(),
    describeLoadedModels(),
    Promise.race([listAllModels(), late]),
  ]);
  return pickSeeingModel(model, { installed, loaded, groups }, favorites);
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

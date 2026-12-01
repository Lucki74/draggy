import { useEffect, useState } from "react";
import { listAllModels } from "../ai/providers";
import type { ModelGroup } from "../ai/providers";
import type { SelectOption } from "../settings/Controls";
import { onProvidersChange } from "./useProviders";
import { swallowed } from "../logger";

/** The enabled providers' ticked models, listed again whenever a provider changes. */
export function useProviderGroups(listedWhenNoneTicked = false): ModelGroup[] {
  const [groups, setGroups] = useState<ModelGroup[]>([]);
  useEffect(() => {
    let live = true;
    const load = () =>
      void listAllModels({ listedWhenNoneTicked })
        .then((found) => live && setGroups(found.filter((group) => group.models.length > 0)))
        .catch(swallowed("providers", "best effort, the screen works without it"));
    load();
    const stop = onProvidersChange(load);
    return () => {
      live = false;
      stop();
    };
  }, [listedWhenNoneTicked]);
  return groups;
}

/** The engine's options, then each provider's under its name; with no provider on, the engine's alone and unheaded. */
export function withProviderModels(engine: SelectOption[], groups: ModelGroup[], engineLabel: string): SelectOption[] {
  if (groups.length === 0) return engine;
  return [
    ...engine.map((option) => ({ ...option, group: engineLabel, groupType: "draggy" })),
    ...groups.flatMap((group) => group.models.map((model) => ({ id: model.ref, label: model.name || model.id, group: group.label, groupType: group.type }))),
  ];
}

import { parseRef } from "../ai/providers";
import type { ProviderInstance } from "../types";
import { Pill } from "./Pill";
import { MODES, rulesFor } from "./routing";
import { setRoutingMode } from "./useProviders";

/** The mode the chosen model runs in, switched from the chat's model picker. */
export function RoutingModes({ instance, model, t }: { instance: ProviderInstance; model: string; t: (key: string) => string }) {
  const ref = parseRef(model);
  if (ref.kind !== "remote" || instance.routingUnread) return null;
  // The core reads the rules under the id without its web search suffix.
  const modelId = ref.modelId.replace(/:online$/, "");
  const { mode } = rulesFor(instance.routing, modelId);
  // Custom is set up in the settings, so here it is only shown when it is what runs.
  const offered = MODES.filter((id) => id !== "custom" || mode === "custom");
  return (
    <div role="group" aria-label={t("routingMode")} className="flex flex-wrap items-center gap-1 px-1.5">
      <span className="me-1 text-[0.6875rem] text-text-secondary">{t("routingMode")}</span>
      {offered.map((id) => (
        <Pill key={id} pressed={id === mode} onClick={() => id !== mode && void setRoutingMode(instance.id, modelId, id)}>
          {t(`routingMode_${id}`)}
        </Pill>
      ))}
    </div>
  );
}

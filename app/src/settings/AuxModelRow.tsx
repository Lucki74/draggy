import { useEffect, useState } from "react";
import { Row, Select } from "./Controls";
import { fill } from "../onboarding/text";
import { refreshAuxRoute, type AuxRoute } from "../ai/auxEngine";
import { selectableModels } from "../modelKinds";
import type { InstalledModel } from "../llama";

const gb = (value: number | null | undefined) => (value == null ? "–" : value.toFixed(1));

/** Picks the local model side jobs run on, and says where it fits beside the main model. */
export default function AuxModelRow({
  value,
  installed,
  chatModel,
  onChange,
  t,
}: {
  value: string;
  installed: InstalledModel[];
  chatModel: string;
  onChange: (auxModel: string) => void;
  t: (key: string) => string;
}) {
  const [route, setRoute] = useState<AuxRoute | null>(null);
  useEffect(() => {
    let live = true;
    void refreshAuxRoute(value).then((next) => live && setRoute(next));
    return () => {
      live = false;
    };
  }, [value, chatModel]);
  const options = [
    { id: "", label: t("auxModelOff") },
    ...selectableModels(installed).map((entry) => ({ id: entry.name, label: entry.name, model: entry.name, hint: entry.parameterSize })),
  ];
  const placement = value && route?.placement;
  return (
    <Row label={t("auxModel")} description={t("auxModelHint")}>
      <div className="flex flex-col items-start gap-1">
        <Select label={t("auxModel")} value={value} options={options} onChange={onChange} />
        {placement && (
          <p className="text-[0.75rem] text-text-tertiary" data-testid="aux-footprint">
            {fill(t(placement === "gpu" ? "auxPlacementGpu" : placement === "cpu" ? "auxPlacementCpu" : "auxPlacementCloud"), {
              main: gb(route.mainGb),
              aux: gb(route.auxGb),
              vram: gb(route.vramGb),
              ram: gb(route.ramGb),
            })}
          </p>
        )}
      </div>
    </Row>
  );
}

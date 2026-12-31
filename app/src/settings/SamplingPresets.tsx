import { generateId } from "../utils";
import { PRESET_FIELDS } from "../ai/sampling";
import type { AppSettings, SamplingPreset } from "../types";
import { NumberInput } from "./ApiServerField";
import { Block, Button, FIELD, Group, Row } from "./Controls";

interface SamplingPresetsProps {
  presets: SamplingPreset[];
  onUpdate: (patch: Partial<AppSettings>) => void;
  t: (key: string) => string;
}

/** The presets a chat can switch between. A field left empty keeps the model's own value. */
export default function SamplingPresets({ presets, onUpdate, t }: SamplingPresetsProps) {
  const change = (id: string, patch: Partial<SamplingPreset>) =>
    onUpdate({ samplingPresets: presets.map((preset) => (preset.id === id ? { ...preset, ...patch } : preset)) });

  return (
    <Group title={t("samplingPresets")} description={t("samplingPresetsHint")}>
      {presets.map((preset) => (
        <Block key={preset.id}>
          <div className="flex items-center gap-2">
            <input
              aria-label={t("samplingPresetName")}
              value={preset.name}
              onChange={(event) => change(preset.id, { name: event.target.value })}
              className={FIELD}
            />
            <Button onClick={() => onUpdate({ samplingPresets: presets.filter((entry) => entry.id !== preset.id) })}>
              {t("samplingPresetRemove")}
            </Button>
          </div>
          <div className="mt-3 flex flex-wrap gap-3">
            {PRESET_FIELDS.map(({ key, label, min, max, integer }) => (
              <label key={key} className="space-y-1 text-[0.75rem] text-text-secondary">
                <span className="block">{t(label)}</span>
                <NumberInput
                  label={t(label)}
                  value={preset[key]}
                  min={min}
                  max={max}
                  integer={integer}
                  optional
                  onCommit={(value) => change(preset.id, { [key]: value ?? undefined })}
                />
              </label>
            ))}
          </div>
        </Block>
      ))}
      <Row label={t("samplingPresetNew")}>
        <Button onClick={() => onUpdate({ samplingPresets: [...presets, { id: generateId(), name: `${t("samplingPreset")} ${presets.length + 1}` }] })}>
          {t("samplingPresetAdd")}
        </Button>
      </Row>
    </Group>
  );
}

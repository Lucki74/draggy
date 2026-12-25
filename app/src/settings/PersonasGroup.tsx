import { PERSONA_TOOLS } from "../chat/personas";
import type { Persona, PersonaTool } from "../types";
import { Button } from "../ui/Button";
import { generateId } from "../utils";
import { NEURAL_VOICES } from "../voice/neuralVoice";
import { Block, Group, Select, Toggle } from "./Controls";

interface PersonasGroupProps {
  personas: Persona[];
  onChange: (personas: Persona[]) => void;
  models: React.ComponentProps<typeof Select>["options"];
  t: (key: string) => string;
}

const FIELD =
  "w-full rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus";

export default function PersonasGroup({ personas, onChange, models, t }: PersonasGroupProps) {
  const patch = (id: string, change: Partial<Persona>) =>
    onChange(personas.map((one) => (one.id === id ? { ...one, ...change } : one)));
  const add = () =>
    onChange([...personas, { id: generateId(), name: `${t("persona")} ${personas.length + 1}`, instructions: "", model: "", voice: "", toolsOff: [] }]);
  const toggleTool = (persona: Persona, tool: PersonaTool, on: boolean) =>
    patch(persona.id, { toolsOff: on ? persona.toolsOff.filter((one) => one !== tool) : [...persona.toolsOff, tool] });

  return (
    <Group title={t("personas")} description={t("personasHint")}>
      {personas.map((persona) => (
        <div key={persona.id} data-testid="persona">
          <Block>
            <div className="space-y-2">
              <input
                type="text"
                value={persona.name}
                onChange={(event) => patch(persona.id, { name: event.target.value })}
                aria-label={t("personaName")}
                placeholder={t("personaName")}
                className={`${FIELD} h-8`}
              />
              <textarea
                value={persona.instructions}
                onChange={(event) => patch(persona.id, { instructions: event.target.value })}
                aria-label={t("personaInstructions")}
                placeholder={t("personaInstructions")}
                rows={3}
                className={`${FIELD} py-2 leading-5`}
              />
            </div>
          </Block>
          {/* Not Rows: settings search lists every Row by its label, and these repeat the chat's own. */}
          <Block>
            <div className="flex flex-wrap items-center gap-x-4 gap-y-2 text-[0.8125rem] text-text-primary">
              <span>{t("model")}</span>
              <Select
                label={t("model")}
                value={persona.model}
                options={[{ id: "", label: t("personaKeep") }, ...models]}
                onChange={(model) => patch(persona.id, { model })}
              />
              <span>{t("voiceLabel")}</span>
              <Select
                label={t("voiceLabel")}
                value={persona.voice}
                options={[{ id: "", label: t("personaKeep") }, ...NEURAL_VOICES.map((voice) => ({ id: voice.id, label: voice.name }))]}
                onChange={(voice) => patch(persona.id, { voice })}
              />
              {PERSONA_TOOLS.map((tool) => (
                <span key={tool.id} className="flex items-center gap-2">
                  {t(tool.label)}
                  <Toggle label={t(tool.label)} checked={!persona.toolsOff.includes(tool.id)} onChange={(on) => toggleTool(persona, tool.id, on)} />
                </span>
              ))}
            </div>
          </Block>
          <Block>
            <Button onClick={() => onChange(personas.filter((one) => one.id !== persona.id))}>{t("remove")}</Button>
          </Block>
        </div>
      ))}
      <Block>
        <Button onClick={add}>{t("personaAdd")}</Button>
      </Block>
    </Group>
  );
}

import type { Persona } from "../types";
import { Chip, Menu } from "../ui";

interface PersonaPickerProps {
  personas: Persona[];
  activeId: string;
  onPick: (personaId: string) => void;
  t: (key: string) => string;
}

/** Sets the chat's persona. Shown once one is saved. */
export default function PersonaPicker({ personas, activeId, onPick, t }: PersonaPickerProps) {
  const active = personas.find((one) => one.id === activeId);
  return (
    <Menu
      label={t("persona")}
      side="top"
      align="end"
      items={[
        { id: "none", label: t("personaNone"), checked: !active, onSelect: () => onPick("") },
        ...personas.map((one) => ({ id: one.id, label: one.name, checked: one.id === active?.id, onSelect: () => onPick(one.id) })),
      ]}
      trigger={(props) => (
        <Chip {...props} dropdown className="max-w-[160px] min-w-0 shrink" label={active?.name || t("persona")} title={t("persona")} />
      )}
    />
  );
}

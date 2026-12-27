import { Icon } from "../ui/icons/Icon";
import { CAPABILITIES } from "./abilities";

type Translate = (key: string) => string;

/** What a model can do as small icons, each named on hover and to screen readers. */
export function CapabilityIcons({ capabilities, t, size = 14 }: { capabilities: string[]; t: Translate; size?: number }) {
  const present = CAPABILITIES.filter((capability) => capabilities.includes(capability.id));
  if (present.length === 0) return null;
  return (
    <span className="inline-flex items-center gap-1.5 text-text-secondary">
      {present.map((capability) => (
        <span key={capability.id} title={t(capability.label)} role="img" aria-label={t(capability.label)} className="inline-flex">
          <Icon name={capability.icon} size={size} />
        </span>
      ))}
    </span>
  );
}

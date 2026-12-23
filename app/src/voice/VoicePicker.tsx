import { Icon } from "../ui/icons/Icon";
import { Menu } from "../ui/Menu";

/** The voice speaking now, as a pill that opens upward onto the others. */

interface VoicePickerProps {
  voices: readonly string[];
  active: string;
  label: string;
  onPick: (voice: string) => void;
}

export default function VoicePicker({ voices, active, label, onPick }: VoicePickerProps) {
  return (
    <Menu
      label={label}
      side="top"
      items={voices.map((voice) => ({ id: voice, label: voice, checked: voice === active, onSelect: () => onPick(voice) }))}
      trigger={(props) => (
        <button
          {...props}
          type="button"
          aria-label={`${label}: ${active}`}
          className="inline-flex h-8 items-center gap-1.5 rounded-pill border border-rule bg-surface-base px-3 text-[0.8125rem] font-medium text-text-primary transition-colors duration-120 hover:bg-surface-raised focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-text-primary focus-visible:ring-offset-2 focus-visible:ring-offset-surface-canvas"
        >
          <Icon name="waveform" size={16} aria-hidden />
          <span>{active}</span>
          <Icon name="caret-up" size={12} className="text-text-tertiary" aria-hidden />
        </button>
      )}
    />
  );
}

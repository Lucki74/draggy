import { useId } from "react";
import { IconButton } from "../ui";

export interface VersionSwitchProps {
  /** Message index in the chat. */
  idx: number;
  /** Zero-based index of the version on screen. */
  slot: number;
  /** Number of versions including the newest. */
  total: number;
  onSwitchVersion: (messageIndex: number, versionIndex: number) => void;
  /** What becomes of the other versions: a tooltip on the count, and what a screen reader adds to both arrows. */
  note?: string;
  t: (key: string) => string;
}

/** The `‹ 2/3 ›` control on a message with other versions; nothing when it has none. */
export function VersionSwitch({ idx, slot, total, onSwitchVersion, note, t }: VersionSwitchProps) {
  const noteId = useId();
  if (total < 2) return null;
  const described = note ? noteId : undefined;
  return (
    <div className="flex items-center text-[0.75rem] text-text-secondary tabular-nums">
      <IconButton name="caret-left" size="sm" label={t("previousVersion")} aria-describedby={described} disabled={slot <= 0} onClick={() => onSwitchVersion(idx, slot - 1)} />
      <span title={note}>
        {slot + 1} / {total}
      </span>
      {note && (
        <span id={noteId} hidden>
          {note}
        </span>
      )}
      <IconButton name="caret-right" size="sm" label={t("nextVersion")} aria-describedby={described} disabled={slot + 1 >= total} onClick={() => onSwitchVersion(idx, slot + 1)} />
    </div>
  );
}
export default VersionSwitch;

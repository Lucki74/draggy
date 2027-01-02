import { useState } from "react";
import { Icon } from "../../ui";
import { useRemoteTools } from "./remoteContext";
import { withControl } from "./terminalKeys";

const KEYS = [
  { label: "esc", data: "\x1b" },
  { label: "tab", data: "\t" },
] as const;
const ARROWS = [
  { icon: "arrow-left", label: "←", data: "\x1b[D" },
  { icon: "arrow-down", label: "↓", data: "\x1b[B" },
  { icon: "arrow-up", label: "↑", data: "\x1b[A" },
  { icon: "arrow-right", label: "→", data: "\x1b[C" },
] as const;

/** The keys a touch keyboard lacks and a field to type in, since that keyboard cannot reach the screen of a shell. */
export function TouchKeys({ onType }: { onType: (data: string) => void }) {
  const { t } = useRemoteTools();
  const [line, setLine] = useState("");
  const [control, setControl] = useState(false);
  const onLine = (text: string) => {
    if (!control) return setLine(text);
    setControl(false);
    // The field may already hold text, so the new character is the one that was not there.
    const typed = text.length > line.length ? text[text.length - 1] : "";
    if (typed) onType(withControl(typed));
  };

  return (
    <>
      <div className="r-keys">
        {KEYS.map((key) => (
          <button key={key.label} type="button" onClick={() => onType(key.data)}>
            {key.label}
          </button>
        ))}
        <button type="button" aria-pressed={control} onClick={() => setControl(!control)}>
          ctrl
        </button>
        {ARROWS.map((key) => (
          <button key={key.icon} type="button" aria-label={key.label} onClick={() => onType(key.data)}>
            <Icon name={key.icon} size={18} />
          </button>
        ))}
      </div>
      <form
        className="r-type"
        onSubmit={(event) => {
          event.preventDefault();
          onType(`${line}\r`);
          setLine("");
        }}
      >
        <span aria-hidden="true">&gt;</span>
        <input
          value={line}
          aria-label={t("terminal")}
          autoCapitalize="none"
          autoCorrect="off"
          autoComplete="off"
          spellCheck={false}
          enterKeyHint="send"
          onChange={(event) => onLine(event.target.value)}
        />
      </form>
    </>
  );
}

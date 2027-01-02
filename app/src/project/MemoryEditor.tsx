import { Checkbox } from "../ui/Checkbox";
import { Dialog } from "../ui/Dialog";
import { useState } from "react";
import { useUnfinished } from "../reload/unfinished";

export interface MemoryTab {
  id: string;
  label: string;
  /** Where it will be written, relative to the project folder, or a scope name. */
  path: string;
  initial: string;
  /** The initial text is not on disk yet, such as a draft, so it saves even when nobody edits it. */
  unsaved?: boolean;
  /** Shown under the path: an off or empty state, or how to edit. */
  note?: string;
  placeholder?: string;
  /** Set when the tab cannot be used yet, such as project notes with no folder open. */
  disabledReason?: string;
  /** A switch under the path, such as trusting this folder for its notes. */
  toggle?: { label: string; checked: boolean; onChange: (checked: boolean) => boolean };
  /** Resolves to null when saved, or the message to show. */
  onSave: (text: string) => Promise<string | null>;
}

interface MemoryEditorProps {
  tabs: MemoryTab[];
  t: (key: string) => string;
  onClose: () => void;
}

/** Edits the project's instructions and the auto memory notes in place. Each tab is an ordinary
 * file or list, so any editor works just as well. */
export default function MemoryEditor({ tabs, t, onClose }: MemoryEditorProps) {
  const [active, setActive] = useState(0);
  const [texts, setTexts] = useState(() => tabs.map((tab) => tab.initial));
  const [saving, setSaving] = useState(false);
  const [checks, setChecks] = useState(() => tabs.map((tab) => tab.toggle?.checked ?? false));
  const [error, setError] = useState<string | null>(null);
  const tab = tabs[active];

  const select = (index: number) => {
    setActive(index);
    setError(null);
  };

  const changed = tabs.map((item, index) => Boolean(item.unsaved) || texts[index] !== item.initial);
  useUnfinished("text", changed.some(Boolean));

  // The open tab always saves, as Save is pressed on it; any other tab when edited or holding a draft.
  const save = async () => {
    setSaving(true);
    for (const [index, item] of tabs.entries()) {
      if (item.disabledReason || (index !== active && !changed[index])) continue;
      const failure = await item.onSave(texts[index]);
      if (failure) {
        setSaving(false);
        setActive(index);
        setError(failure);
        return;
      }
    }
    setSaving(false);
    onClose();
  };

  return (
    <Dialog
      open
      onClose={() => {
        if (!saving) onClose();
      }}
      // A stray click beside the editor would throw away every tab's changes, so only Escape, X or Cancel close it then.
      scrimCloses={!changed.some(Boolean)}
      title={t("projectMemory")}
      closeLabel={t("closeDialog")}
      width={672}
      actions={
        <>
          <button
            onClick={onClose}
            disabled={saving}
            className="rounded-xl border border-rule px-4 py-2 text-xs font-medium text-text-secondary hover:text-text-primary disabled:opacity-50"
          >
            {t("cancel")}
          </button>

          <button
            onClick={() => void save()}
            disabled={saving || Boolean(tab.disabledReason)}
            className="rounded-xl bg-[var(--bg-inverted)] px-4 py-2 text-xs font-medium text-action-fg transition-opacity hover:opacity-90 disabled:opacity-50"
          >
            {t("save")}
          </button>
        </>
      }
    >
      <div role="tablist" className="flex flex-wrap gap-1">
        {tabs.map((item, index) => (
          <button
            key={item.id}
            role="tab"
            aria-selected={index === active}
            disabled={Boolean(item.disabledReason)}
            onClick={() => select(index)}
            className={`rounded-lg px-3 py-1.5 text-xs font-medium ${
              index === active ? "bg-[var(--bg-inverted)] text-action-fg" : "text-text-secondary hover:text-text-primary"
            }`}
          >
            {item.label}
          </button>
        ))}
      </div>

      <p className="mt-2 text-xs text-[var(--text-muted)]">
        {tab.path} · {t("memoryHint")}
      </p>
      {tab.note && <p className="mt-1 text-xs text-[var(--text-muted)]">{tab.note}</p>}
      {tab.disabledReason && <p className="mt-1 text-xs text-[var(--text-muted)]">{tab.disabledReason}</p>}
      {tab.toggle && (
        <label className="mt-2 flex items-center gap-2 text-xs">
          <Checkbox
            checked={checks[active]}
            onChange={(next) => {
              if (tab.toggle?.onChange(next)) setChecks(checks.map((value, index) => (index === active ? next : value)));
              else setError(t("memorySaveFailed"));
            }}
          />
          {tab.toggle.label}
        </label>
      )}

      <textarea
        data-autofocus
        value={texts[active]}
        onChange={(event) => setTexts(texts.map((value, index) => (index === active ? event.target.value : value)))}
        placeholder={tab.placeholder}
        spellCheck={false}
        aria-label={tab.label}
        className="mt-4 h-80 w-full resize-none rounded-xl border border-rule bg-[var(--bg-base)] p-3 font-mono text-xs leading-5 outline-none"
      />

      {error && (
        <p role="alert" className="mt-2 text-xs text-danger">
          {t("memorySaveFailed")} {error}
        </p>
      )}

    </Dialog>
  );
}

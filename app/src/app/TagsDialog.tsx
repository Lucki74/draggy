import { useState } from "react";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { composing } from "../ui/shortcuts";
import { parseTags } from "./sessionView";

interface Props {
  initial: string[];
  /** Tags other sessions already carry, offered so they are not retyped. */
  known: string[];
  onSave: (tags: string[]) => void;
  onClose: () => void;
  t: (key: string) => string;
}

export function TagsDialog({ initial, known, onSave, onClose, t }: Props) {
  const [text, setText] = useState(initial.join(", "));
  const chosen = parseTags(text);
  const offered = known.filter((tag) => !chosen.some((own) => own.toLowerCase() === tag.toLowerCase()));
  const save = () => {
    onSave(chosen);
    onClose();
  };

  return (
    <Dialog
      open
      onClose={onClose}
      title={t("sessionTags")}
      description={t("sessionTagsHint")}
      closeLabel={t("closeDialog")}
      width={380}
      actions={
        <>
          <Button variant="secondary" onClick={onClose}>
            {t("cancel")}
          </Button>
          <Button onClick={save}>{t("save")}</Button>
        </>
      }
    >
      <input
        data-autofocus
        value={text}
        aria-label={t("sessionTags")}
        onChange={(event) => setText(event.target.value)}
        onKeyDown={(event) => {
          if (event.key !== "Enter" || composing(event)) return;
          event.preventDefault();
          save();
        }}
        className="w-full h-9 px-3 rounded-sm bg-surface-tint border border-rule text-[0.875rem] text-text-primary outline-none focus:border-rule-control"
      />
      {offered.length > 0 && (
        <div className="mt-2 flex flex-wrap gap-1">
          {offered.map((tag) => (
            <Button key={tag} variant="secondary" onClick={() => setText([...chosen, tag].join(", "))}>
              {tag}
            </Button>
          ))}
        </div>
      )}
    </Dialog>
  );
}

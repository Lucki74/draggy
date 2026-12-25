import { useState } from "react";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { blanksOf, fillBlanks } from "./savedPrompts";
import type { SavedPrompt } from "../types";

/** One field per blank; the filled text goes to the composer, to be read over before it is sent. */
export default function PromptFillDialog({
  prompt,
  onInsert,
  onClose,
  t,
}: {
  prompt: SavedPrompt;
  onInsert: (text: string) => void;
  onClose: () => void;
  t: (key: string) => string;
}) {
  const [values, setValues] = useState<Record<string, string>>({});
  const blanks = blanksOf(prompt.body);
  const complete = blanks.every((blank) => Object.hasOwn(values, blank) && values[blank].trim());
  const insert = () => {
    if (complete) onInsert(fillBlanks(prompt.body, values));
  };

  return (
    <Dialog
      open
      onClose={onClose}
      title={t("promptFillTitle")}
      description={`/${prompt.name}`}
      closeLabel={t("cancel")}
      scrimCloses={false}
      actions={
        <>
          <Button variant="secondary" onClick={onClose}>
            {t("cancel")}
          </Button>
          <Button variant="primary" onClick={insert} disabled={!complete}>
            {t("promptInsert")}
          </Button>
        </>
      }
    >
      <form
        className="space-y-3"
        onSubmit={(event) => {
          event.preventDefault();
          insert();
        }}
      >
        {blanks.map((blank, index) => (
          <label key={blank} className="block space-y-1 text-[0.8125rem] text-text-secondary">
            <span>{blank}</span>
            <input
              data-autofocus={index === 0 || undefined}
              value={Object.hasOwn(values, blank) ? values[blank] : ""}
              onChange={(event) => setValues({ ...values, [blank]: event.target.value })}
              className="block h-8 w-full rounded-sm bg-surface-base px-3 text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] outline-none focus-visible:ring-2 focus-visible:ring-focus"
            />
          </label>
        ))}
        {/* Lets Enter submit, since the visible button sits outside the form. */}
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}

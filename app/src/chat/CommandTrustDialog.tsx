import { useEffect, useRef, useState } from "react";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { setCommandTrustPrompt } from "./customCommandStore";

interface Asked {
  id: number;
  folder: string;
  answer: (trusted: boolean | null) => void;
}

/** The second half of a double-click, or a key held down, comes sooner than anyone reads the next folder's name. */
const TOO_SOON_MS = 500;

/** Asks whether a folder's own commands and agents may run, whenever the command store meets a new folder.
 * Only the two buttons are an answer to remember; closing the question means "not now". */
export function CommandTrustDialog({ t }: { t: (key: string) => string }) {
  const [asked, setAsked] = useState<Asked[]>([]);
  const nextId = useRef(0);
  const answeredAt = useRef(-Infinity);

  useEffect(() => {
    setCommandTrustPrompt(
      (folder) => new Promise((answer) => setAsked((waiting) => [...waiting, { id: (nextId.current += 1), folder, answer }])),
    );
    return () => setCommandTrustPrompt(null);
  }, []);

  const [first] = asked;
  if (!first) return null;
  const answer = (trusted: boolean | null) => {
    const now = performance.now();
    if (now - answeredAt.current < TOO_SOON_MS) return;
    answeredAt.current = now;
    setAsked((waiting) => waiting.filter((one) => one !== first));
    first.answer(trusted);
  };

  return (
    // A dialog of its own for each question, so the focus never stays on "Trust" for the next folder.
    <Dialog
      key={first.id}
      open
      onClose={() => answer(null)}
      title={t("commandTrustTitle")}
      description={t("commandTrustBody")}
      closeLabel={t("closeDialog")}
      actions={
        <>
          <Button variant="secondary" onClick={() => answer(false)}>
            {t("commandTrustNo")}
          </Button>
          <Button onClick={() => answer(true)}>{t("commandTrustYes")}</Button>
        </>
      }
    >
      <p className="font-mono text-[0.8125rem] break-all text-text-primary">{first.folder}</p>
    </Dialog>
  );
}

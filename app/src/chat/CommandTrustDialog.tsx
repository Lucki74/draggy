import { useEffect, useState } from "react";
import { ConfirmDialog } from "../settings/Controls";
import { setCommandTrustPrompt } from "./customCommandStore";

interface Asked {
  folder: string;
  answer: (trusted: boolean) => void;
}

/** Asks whether a folder's own commands and agents may run, whenever the command store meets a new folder. */
export function CommandTrustDialog({ t }: { t: (key: string) => string }) {
  const [asked, setAsked] = useState<Asked[]>([]);

  useEffect(() => {
    setCommandTrustPrompt((folder) => new Promise((answer) => setAsked((waiting) => [...waiting, { folder, answer }])));
    return () => setCommandTrustPrompt(null);
  }, []);

  const [first] = asked;
  if (!first) return null;
  const answer = (trusted: boolean) => {
    setAsked((waiting) => waiting.filter((one) => one !== first));
    first.answer(trusted);
  };

  return (
    <ConfirmDialog
      tone="primary"
      title={t("commandTrustTitle")}
      body={t("commandTrustBody")}
      confirmLabel={t("commandTrustYes")}
      cancelLabel={t("commandTrustNo")}
      onConfirm={() => answer(true)}
      onCancel={() => answer(false)}
    >
      <p className="font-mono text-[0.8125rem] break-all text-text-primary">{first.folder}</p>
    </ConfirmDialog>
  );
}

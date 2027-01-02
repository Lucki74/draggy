import { useState } from "react";
import { Dialog } from "../ui/Dialog";
import { Button } from "../ui/Button";
import { Checkbox } from "../ui/Checkbox";
import { SegmentedControl } from "../ui/SegmentedControl";

export type TranscriptFormat = "md" | "html" | "pdf";
export type ChatExportFormat = TranscriptFormat | "session" | "recipe";

/** What goes into a Markdown, HTML or PDF transcript. */
export interface ExportChoices {
  steps: boolean;
  thinking: boolean;
}

export interface ExportDialogProps {
  open: boolean;
  onClose: () => void;
  t: (key: string) => string;
  onExport: (format: ChatExportFormat, choices?: ExportChoices) => void;
  onCopy?: (format: Exclude<TranscriptFormat, "pdf"> | "session", choices?: ExportChoices) => void;
}

/** One place to save or copy a chat: the transcript format and what it holds, with the recipe and
 * the whole session file kept under More. */
export function ExportDialog({ open, onClose, t, onExport, onCopy }: ExportDialogProps) {
  const [format, setFormat] = useState<TranscriptFormat>("md");
  const [steps, setSteps] = useState(true);
  const [thinking, setThinking] = useState(true);
  const choices = { steps, thinking };

  const run = (action: () => void) => {
    action();
    onClose();
  };

  const formats = [
    { value: "md" as const, label: "Markdown" },
    { value: "html" as const, label: "HTML" },
    { value: "pdf" as const, label: "PDF" },
  ];

  return (
    <Dialog
      open={open}
      onClose={onClose}
      title={t("exportChatTitle")}
      closeLabel={t("closeDialog")}
      width={380}
      actions={
        <>
          {onCopy && format !== "pdf" && (
            <Button variant="secondary" onClick={() => run(() => onCopy(format, choices))}>
              {t("copy")}
            </Button>
          )}
          <Button data-autofocus onClick={() => run(() => onExport(format, choices))}>
            {t("save")}
          </Button>
        </>
      }
    >
      <div className="space-y-4">
        <SegmentedControl options={formats} value={format} onChange={setFormat} fill ariaLabel={t("exportFormat")} />
        <div className="space-y-2 text-[0.8125rem] text-text-primary">
          <label className="flex items-center gap-2 cursor-pointer">
            <Checkbox checked={steps} onChange={setSteps} />
            {t("exportIncludeSteps")}
          </label>
          <label className="flex items-center gap-2 cursor-pointer">
            <Checkbox checked={thinking} onChange={setThinking} />
            {t("exportIncludeThinking")}
          </label>
        </div>
        <div className="flex items-center gap-2 pt-3 border-t border-rule text-xs text-text-tertiary">
          <span className="me-auto">{t("exportMore")}</span>
          <Button variant="ghost" size="dense" onClick={() => run(() => onExport("recipe"))}>
            {t("recipeExportChat")}
          </Button>
          <Button variant="ghost" size="dense" onClick={() => run(() => onExport("session"))}>
            {t("exportSessionFile")}
          </Button>
        </div>
      </div>
    </Dialog>
  );
}

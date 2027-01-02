import { useState, type RefObject } from "react";
import { createPortal } from "react-dom";
import type { Attachment } from "../types";
import { Button, Dialog, Icon, IconButton } from "../ui";
import { copyText } from "../utils";
import { pastedLabel } from "./pastedText";

/** Enough to tell two cards apart; the rest is cut by the card's width. */
const FIRST_WORDS_CHARS = 120;

/** A long paste as a small card that opens on a click. In the message box it can also be put back as text or removed. */
export function PastedCard({
  file,
  onPutBack,
  onRemove,
  messageBox,
  t,
}: {
  file: Attachment;
  onPutBack?: () => void;
  onRemove?: () => void;
  /** Where the focus goes after a look at the text: undo takes the card back only from there. */
  messageBox?: RefObject<HTMLTextAreaElement | null>;
  t: (key: string) => string;
}) {
  const [open, setOpen] = useState(false);
  const [copied, setCopied] = useState(false);
  const label = pastedLabel(file, t);
  const firstWords = file.content.trimStart().slice(0, FIRST_WORDS_CHARS).split("\n")[0];

  const close = () => {
    setOpen(false);
    setCopied(false);
  };

  return (
    <div className="inline-flex max-w-full items-center rounded-md border border-rule bg-surface-base transition-colors duration-120 hover:border-rule-strong">
      <button
        type="button"
        disabled={!file.content}
        aria-haspopup="dialog"
        onClick={() => setOpen(true)}
        className="flex min-w-0 cursor-pointer items-center gap-2 rounded-md py-1.5 ps-2.5 pe-2.5 text-start focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-text-primary disabled:cursor-default"
      >
        <Icon name="file-text" size={20} className="shrink-0 text-text-secondary" />
        <span className="flex min-w-0 flex-col">
          <span className="truncate text-[0.8125rem] leading-[1.125rem] text-text-primary">{label}</span>
          {firstWords && (
            <span dir="auto" className="max-w-[220px] truncate text-[0.75rem] leading-4 text-text-secondary">
              {firstWords}
            </span>
          )}
        </span>
      </button>
      {onPutBack && <IconButton name="text-aa" size="dense" label={t("pastedPutBack")} onClick={onPutBack} />}
      {onRemove && <IconButton name="x" size="dense" label={t("remove")} onClick={onRemove} className="me-1" />}

      {/* A message row contains its own layout, which would clip a dialog rendered inside it. */}
      {open &&
        createPortal(
          <Dialog
            open
            onClose={close}
            title={label}
            closeLabel={t("closeDialog")}
            width={760}
            returnTo={messageBox}
            actions={
              <Button variant="secondary" onClick={() => void copyText(file.content).then(setCopied)}>
                <Icon name={copied ? "check" : "copy"} size={16} />
                {t("copy")}
              </Button>
            }
          >
            <pre
              tabIndex={0}
              data-autofocus
              aria-label={label}
              dir="auto"
              className="max-h-[56vh] overflow-y-auto rounded-md bg-surface-raised p-3 font-mono text-[0.8125rem] leading-5 whitespace-pre-wrap text-text-primary wrap-anywhere focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-text-primary"
            >
              {file.content}
            </pre>
          </Dialog>,
          document.body,
        )}
    </div>
  );
}

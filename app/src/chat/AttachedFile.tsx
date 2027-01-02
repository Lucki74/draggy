import { useState } from "react";
import { withoutControlChars } from "../utils";
import type { Attachment } from "../types";
import { Dialog, Icon } from "../ui";
import { DOCUMENT_EXTENSIONS, extensionOf } from "./attachments";
import { FilePreview } from "./FilePreview";

const PILL = "inline-flex items-center gap-1.5 h-7 px-2.5 rounded-pill border border-rule bg-surface-base text-[0.8125rem] text-text-secondary";
const SCROLLER = "max-h-[60vh] overflow-y-auto rounded-sm border border-rule outline-none focus-visible:ring-2 focus-visible:ring-focus";

/** As much as the preview of a made file shows. */
const SHOWN_CHARS = 200 * 1024;

/** The sheets of a workbook's text, which names each one on a line of its own. */
function sheetsOf(text: string): { name: string; rows: string }[] {
  const [before, ...parts] = text.split(/^--- Sheet: (.*) ---$/m);
  const sheets = before.trim() ? [{ name: "", rows: before }] : [];
  for (let at = 0; at < parts.length; at += 2) sheets.push({ name: parts[at], rows: parts[at + 1].trim() });
  return sheets;
}

/** What the chat keeps of a file, drawn by the preview of made files where that fits its text. */
function FileText({ name, text, t }: { name: string; text: string; t: (key: string) => string }) {
  const extension = extensionOf(name);
  if (extension === "xlsx") {
    return (
      <div role="region" aria-label={name} tabIndex={0} className={`${SCROLLER} flex flex-col`}>
        {sheetsOf(text).map((sheet, at) => (
          <section key={at}>
            {sheet.name && <h3 className="px-3 py-2 text-[0.8125rem] font-medium text-text-primary">{sheet.name}</h3>}
            <FilePreview filename="sheet.csv" content={sheet.rows} t={t} fullHeight />
          </section>
        ))}
      </div>
    );
  }
  // Their paragraphs are single lines, which Markdown would run together.
  if (["docx", "pdf", "txt"].includes(extension)) {
    return (
      <div role="region" aria-label={name} tabIndex={0} dir="auto" className={`${SCROLLER} whitespace-pre-wrap wrap-anywhere p-4 text-[0.875rem] leading-6 text-text-primary`}>
        {withoutControlChars(text)}
      </div>
    );
  }
  const shown = extension === "pptx" ? text.replace(/(?:^|\n\n)--- Slide \d+ ---\n/g, "\n---\n") : text;
  return (
    <div className="flex max-h-[60vh] flex-col overflow-hidden rounded-sm border border-rule">
      <FilePreview filename={name} content={shown} t={t} fullHeight />
    </div>
  );
}

/** A file sent with a message, by its name. A click opens its text; a phone gets names only, so there it stays a name. */
export function AttachedFile({ file, t }: { file: Attachment; t: (key: string) => string }) {
  const [open, setOpen] = useState(false);
  const label = (
    <>
      <Icon name={file.type.startsWith("video/") ? "film-strip" : "file-text"} size={14} />
      <span className="truncate max-w-[180px] text-text-primary">{file.name}</span>
    </>
  );
  if (!file.content || file.type.startsWith("video/")) return <span title={file.name} className={PILL}>{label}</span>;
  return (
    <>
      <button
        type="button"
        title={file.name}
        aria-haspopup="dialog"
        onClick={() => setOpen(true)}
        className={`${PILL} cursor-pointer hover:border-rule-strong focus-visible:outline-2 focus-visible:outline-offset-2`}
      >
        {label}
      </button>
      <Dialog
        open={open}
        onClose={() => setOpen(false)}
        title={<span className="wrap-anywhere">{file.name}</span>}
        description={DOCUMENT_EXTENSIONS.includes(extensionOf(file.name)) ? t("attachedTextOnly") : undefined}
        closeLabel={t("closeDialog")}
        width={760}
      >
        <FileText name={file.name} text={file.content.slice(0, SHOWN_CHARS)} t={t} />
        {file.content.length > SHOWN_CHARS && <p className="mt-2 text-[0.75rem] text-text-secondary">{t("previewTruncated")}</p>}
      </Dialog>
    </>
  );
}

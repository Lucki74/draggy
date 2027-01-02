import { useContext, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import { withoutControlChars } from "../utils";
import { Button, IconButton, Lightbox } from "../ui";
import { composing, modHeld } from "../ui/shortcuts";
import { AttachedFile } from "./AttachedFile";
import { looksLikeImage } from "./attachments";
import { EnterSendsContext } from "./enterSendsContext";
import { messageEdits, useOpenEdit } from "./openEdits";
import { VideoTurnCard } from "./VideoAttachment";
import { PastedCard } from "./PastedCard";
import { isPasted } from "./pastedText";
import { videoRefOf } from "./videoRef";
import { VersionSwitch } from "./VersionSwitch";
import type { Attachment, Message } from "../types";

export interface UserTurnProps {
  msg: Message;
  idx: number;
  text: string;
  /** Left out where the turn is read only, which hides Edit. */
  onEditMessage?: (messageIndex: number, newContent: string) => void;
  onSwitchVersion: (messageIndex: number, versionIndex: number) => void;
  onFork?: (index: number) => void;
  /** Opens the rewind preview for this message. */
  onRewind?: (index: number) => void;
  forkDisabled?: boolean;
  copiedIndex: number | null;
  copyToClipboard: (text: string, idx: number) => void;
  totalVersions: number;
  currentVersionIndex: number;
  t: (key: string) => string;
}

// The user's own turn: a raised block on the end side, attachments above it, editable in place.
export function UserTurn({
  msg,
  idx,
  text,
  onEditMessage,
  onSwitchVersion,
  onFork,
  onRewind,
  forkDisabled,
  copiedIndex,
  copyToClipboard,
  totalVersions,
  currentVersionIndex,
  t,
}: UserTurnProps) {
  const [edit, setEdit] = useOpenEdit(messageEdits, msg.id);
  // Open until the sent edit is the message, so cancelling the rewind it asks for keeps the typed text.
  const hasLanded = edit?.sentAt !== undefined && (totalVersions !== edit.sentAt || text === edit.text);
  const isEditing = edit !== undefined && !hasLanded;
  const editContent = edit?.text ?? "";
  const editWidth = edit?.width ?? 0;
  // Only the button gives the box the focus. A row that comes back into view leaves it where it is.
  const [openedHere, setOpenedHere] = useState(false);
  const [previewFile, setPreviewFile] = useState<Attachment | null>(null);
  const bubbleRef = useRef<HTMLDivElement>(null);
  const editorRef = useRef<HTMLTextAreaElement>(null);
  const editButtonRef = useRef<HTMLButtonElement>(null);
  const cancelled = useRef(false);
  const enterSends = useContext(EnterSendsContext);
  const attachments = msg.attachments ?? [];
  const typed = msg.typedText ?? msg.content;
  const emptyEdit = !editContent.trim() && attachments.length === 0;

  useEffect(() => {
    if (hasLanded) setEdit();
  }, [hasLanded, setEdit]);

  const sendEdit = () => {
    if (emptyEdit) return;
    setEdit({ text: editContent, width: editWidth, sentAt: totalVersions });
    onEditMessage?.(idx, editContent);
  };
  const cancelEdit = () => {
    cancelled.current = true;
    setEdit();
  };

  // The box that had the focus is gone, so the keyboard goes on from the button that opened it.
  useLayoutEffect(() => {
    if (isEditing || !cancelled.current) return;
    cancelled.current = false;
    editButtonRef.current?.focus();
  }, [isEditing]);

  // The same keys as the message box of the page it is on.
  const onEditKeyDown = (event: KeyboardEvent) => {
    if (composing(event)) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      cancelEdit();
      return;
    }
    if (event.key !== "Enter" || !enterSends) return;
    if (!modHeld(event) && (event.shiftKey || event.ctrlKey)) return;
    event.preventDefault();
    if (!event.repeat) sendEdit();
  };

  // The editor grows with its text instead of scrolling inside a small box.
  useLayoutEffect(() => {
    const field = editorRef.current;
    if (!field) return;
    field.style.height = "auto";
    field.style.height = `${field.scrollHeight}px`;
  }, [isEditing, editContent, editWidth]);

  return (
    // Full width only while editing, so the edit box's min width resolves but hover still reveals the actions only over the turn.
    <div className={`group/turn flex flex-col items-end gap-1.5 max-w-full ${isEditing ? "w-full" : ""}`}>
      {attachments.length > 0 && (
        <div className="flex flex-wrap gap-2 justify-end">
          {attachments.map((file, fIdx) => {
            const video = videoRefOf(file);
            if (video) return <VideoTurnCard key={fIdx} video={video} t={t} />;
            if (isPasted(file)) return <PastedCard key={fIdx} file={file} t={t} />;
            return file.type.startsWith("image/") || (looksLikeImage({ ...file, size: 0 }) && file.content.startsWith("data:image")) ? (
              <button
                key={fIdx}
                type="button"
                onClick={() => setPreviewFile(file)}
                disabled={!file.content}
                title={file.name}
                className="rounded-sm overflow-hidden border border-rule hover:border-rule-strong focus-visible:outline-2 focus-visible:outline-offset-2 cursor-pointer"
              >
                {file.content ? <img src={file.content} alt={file.name} className="block w-40 h-40 object-cover" /> : <span className="block w-40 h-40 bg-surface-raised" />}
              </button>
            ) : (
              <AttachedFile key={fIdx} file={file} t={t} />
            );
          })}
        </div>
      )}

      {isEditing ? (
        <div
          className="flex flex-col gap-2 max-w-full min-w-[min(320px,100%)] px-4 py-2.5 rounded-md bg-surface-raised"
          style={{ width: editWidth || undefined }}
        >
          <textarea
            ref={editorRef}
            rows={1}
            value={editContent}
            onChange={(e) => setEdit({ text: e.target.value, width: editWidth })}
            onKeyDown={onEditKeyDown}
            aria-label={t("edit")}
            enterKeyHint={enterSends ? "send" : "enter"}
            dir="auto"
            autoFocus={openedHere}
            className="w-full bg-transparent outline-none resize-none overflow-hidden text-text-primary leading-6"
            style={{ fontSize: "var(--chat-font-size)" }}
          />
          <div className="flex justify-end gap-2">
            <Button variant="ghost" size="dense" onClick={cancelEdit}>
              {t("cancel")}
            </Button>
            <Button
              variant="primary"
              size="dense"
              disabled={emptyEdit}
              onClick={sendEdit}
            >
              {t("send")}
            </Button>
          </div>
        </div>
      ) : (
        <div
          ref={bubbleRef}
          className="px-4 py-2.5 rounded-md bg-surface-raised text-text-primary leading-6 wrap-anywhere max-w-full"
          style={{ fontSize: "var(--chat-font-size)" }}
          dir="auto"
        >
          {/* Typed text is shown as written, so markdown characters and line breaks survive. */}
          <div className="whitespace-pre-wrap">
            {typed.trim()
              ? withoutControlChars(typed)
              : attachments.length > 0
                ? `[${t("attachedFiles")}]`
                : ""}
          </div>
        </div>
      )}

      {!isEditing && (
        <div className="flex items-center gap-1">
          <div className="flex items-center gap-1 opacity-0 group-hover/turn:opacity-100 group-focus-within/turn:opacity-100 transition-opacity">
            {typed.trim() !== "" && (
              <IconButton
                name={copiedIndex === idx ? "check" : "copy"}
                size="sm"
                label={t("copy")}
                onClick={() => copyToClipboard(typed, idx)}
              />
            )}
            {onEditMessage && (
              <IconButton
                ref={editButtonRef}
                name="pencil-simple"
                label={forkDisabled ? t("editBusy") : t("edit")}
                size="sm"
                disabled={forkDisabled}
                onClick={() => {
                  setOpenedHere(true);
                  setEdit({ text, width: bubbleRef.current?.offsetWidth ?? 0 });
                }}
              />
            )}
            {onFork && idx > 0 && (
              <IconButton
                name="git-branch"
                label={forkDisabled ? t("forkBusy") : t("forkChat")}
                size="sm"
                disabled={forkDisabled}
                onClick={() => onFork(idx)}
              />
            )}
            {onRewind && (
              <IconButton
                name="arrow-counter-clockwise"
                label={forkDisabled ? t("rewindBusy") : t("rewindChat")}
                size="sm"
                disabled={forkDisabled}
                onClick={() => onRewind(idx)}
              />
            )}
          </div>
          {/* Always in sight: after an edit it is the only sign that the earlier answers are still there. */}
          <VersionSwitch idx={idx} slot={currentVersionIndex} total={totalVersions} onSwitchVersion={onSwitchVersion} note={t("versionsKept")} t={t} />
        </div>
      )}

      <Lightbox
        open={Boolean(previewFile)}
        src={previewFile?.content}
        alt={previewFile?.name}
        onClose={() => setPreviewFile(null)}
      />
    </div>
  );
}
export default UserTurn;

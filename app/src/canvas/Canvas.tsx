import { useCallback, useContext, useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import { Icon } from "../ui/icons/Icon";

import { Menu } from "../ui/Menu";
import { Toast } from "../ui/Toast";
import type { MenuEntry } from "../ui/Menu";
import type { FileSource } from "../files/FileTree";
import { baseName } from "../files/tree";
import { ConfirmDialog } from "../settings/Controls";
import {
  afterSave,
  fieldText,
  isCodeFile,
  isDirty,
  isHtmlFile,
  isImageFile,
  isMarkdownFile,
  isMediaFile,
  isPdfFile,
  keepMine,
  lineCount,
  onDiskChange,
  prismLanguageOf,
  readChange,
  takeTheirs,
  typedInto,
} from "./drafts";
import type { CanvasState, FileChange } from "./drafts";
import { forgetUnsaved, isKept, keepUnsaved, reopenState, takeMove, writeInTurn, writesEnded } from "./unsaved";
import { backendError } from "../backendErrors";
import { copyText } from "../utils";
import { logSwallow } from "../logger";
import ReactMarkdown from "react-markdown";
import CodeLayer from "./CodeLayer";
import {
  DOCUMENT_REMARK_PLUGINS,
  MARKDOWN_COMPONENTS,
  REHYPE_PLUGINS,
} from "../chat/markdown";
import { OpenOutsideContext } from "../chat/openFileContext";
import { isTab, letterKey, modHeld } from "../ui/shortcuts";
import { holdReload } from "../reload/unfinished";

const AUTOSAVE_MS = 800;
/** The field and the coloured text behind it, which have to put every letter in the same place. */
const CODE_BOX = {
  padding: "12px",
  fontSize: "0.8125rem",
  lineHeight: "1.25rem",
  fontFamily: "var(--font-mono)",
  tabSize: 2,
  whiteSpace: "pre-wrap",
  overflowWrap: "anywhere",
} as const;

interface CanvasProps {
  workspaceId: string;
  path: string;
  t: (key: string) => string;
  onClose: () => void;
  /** The file was moved while open; the canvas follows it to its new name. */
  onMoved?: (path: string) => void;
  /** Answers whether the file is gone. */
  onDelete?: () => Promise<boolean>;
  onRename?: (newName: string) => void | Promise<void>;
  allowExternal?: boolean;
  onOpenBrowser?: (url: string) => void;
  /** Where a file on another computer is read. It can be looked at and copied there, and not changed. */
  source?: FileSource;
}

/** A project file beside the chat that both the user and the model edit. Saves use the guarded
 * write, so every save is checkpointed and undoable. */
export default function Canvas({
  workspaceId,
  path,
  t,
  onMoved,
  onDelete,
  onRename,
  allowExternal = true,
  onOpenBrowser,
  source,
}: CanvasProps) {
  const [state, setState] = useState<CanvasState | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [copyProblem, setCopyProblem] = useState<string | null>(null);
  /** Where the last copy was saved, until its message goes. */
  const [savedCopy, setSavedCopy] = useState<string | null>(null);
  const closeSavedCopy = useCallback(() => setSavedCopy(null), []);
  const [notUtf8, setNotUtf8] = useState(false);
  const [saving, setSaving] = useState(false);
  const [viewMode, setViewMode] = useState<"edit" | "preview">("edit");
  const openOutside = useContext(OpenOutsideContext);
  const [renaming, setRenaming] = useState(false);
  const [renameDraft, setRenameDraft] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [moving, setMoving] = useState(false);

  const isMarkdown = isMarkdownFile(path);
  const isImage = isImageFile(path);
  const isSvg = path.toLowerCase().endsWith(".svg");
  const isPdf = isPdfFile(path);
  const isMedia = isMediaFile(path);
  const isHtml = isHtmlFile(path);
  const isCode = isCodeFile(path);
  const activeMode = isMarkdown || isSvg ? viewMode : "edit";

  const [imageDataUrl, setImageDataUrl] = useState<string | null>(null);
  const [, setImageDimensions] = useState<{
    width: number;
    height: number;
  } | null>(null);
  const [, setImageBytes] = useState<number>(0);
  const [zoom, setZoom] = useState<number>(1);

  const textareaRef = useRef<HTMLTextAreaElement>(null);

  const disk = window.draggy?.files;
  const api = source ?? disk;
  const latest = useRef<{ state: CanvasState | null; deleting: boolean }>({ state: null, deleting: false });
  /** The text of the save under way. */
  const writingText = useRef<string | null>(null);
  const movedTo = useRef<string | null>(null);
  /** Settles when the rename under way has ended, with the save before it. */
  const renameEnds = useRef<Promise<unknown> | null>(null);
  const deleted = useRef(false);

  // The app around the file draws it again at any time. Only another file may be read anew, or typed text would be lost.
  const tellMoved = useEffectEvent((to: string) => onMoved?.(to));
  const couldNotOpen = useEffectEvent((error: string | undefined) => backendError(error) || t("canvasCouldNotOpen"));

  // Opening, and following the file when something else changes it.
  useEffect(() => {
    // A PDF is not read: the app's CSP allows no frame to show it in, so the pane offers the system viewer.
    if (!api || isPdfFile(path)) return;

    let current = true;

    // Read after the writes under way, or the user's own save would look like a change from outside.
    const load = (apply: (text: string) => void) =>
      writesEnded(workspaceId, path)
        .then(() => api.read(workspaceId, path))
        .then((result) => {
          if (!current) return;

          if (!result?.success) {
            setProblem(couldNotOpen(result?.error));
            return;
          }

          setNotUtf8(result.notUtf8 === true);
          if (result.isImage || result.isMedia || isImageFile(path)) {
            setImageDataUrl(result.dataUrl || "");
            setImageBytes(result.bytes || 0);
            if (typeof result.text === "string" && result.text) {
              apply(result.text);
            }
            setProblem(null);
            return;
          }

          if (typeof result.text !== "string") {
            setProblem(couldNotOpen(result?.error));
            return;
          }

          setProblem(null);
          apply(result.text);
        });

    void load((text) => setState(reopenState(workspaceId, path, text)));

    const stop = api.onChanged?.((change: FileChange) => {
      const meaning = readChange({ workspaceId, path }, change);

      if (meaning === "moved") {
        movedTo.current = change.path;
        tellMoved(change.path);
      }
      if (meaning !== "changed") return;

      void load((text) =>
        setState((previous) => (previous ? onDiskChange(previous, text) : reopenState(workspaceId, path, text))),
      );
    });

    return () => {
      current = false;
      stop?.();
    };
  }, [api, workspaceId, path]);

  const save = async () => {
    if (!disk || source || !state || notUtf8 || saving || deleting || moving) return;

    const text = state.draft;
    writingText.current = text;
    setSaving(true);

    try {
      const result = await writeInTurn(workspaceId, path, () => disk.write(workspaceId, path, text));

      if (!result?.success) {
        setProblem(backendError(result?.error) || t("canvasCouldNotOpen"));
        return;
      }

      setProblem(null);
      setState((previous) => (previous ? afterSave(previous, text) : previous));
    } finally {
      writingText.current = null;
      setSaving(false);
    }
  };

  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (modHeld(event) && !event.altKey && letterKey(event) === "s") {
      event.preventDefault();
      void save();
      return;
    }
    if (isTab(event) && !notUtf8 && !source) {
      event.preventDefault();
      // Typed by the browser: a value set from code would empty its undo history.
      document.execCommand("insertText", false, "  ");
    }
  };

  const dirty = state ? isDirty(state) : false;
  const shown = useMemo(() => fieldText(state?.draft ?? ""), [state?.draft]);

  // Saving is automatic: a pause in typing writes the file. A change that landed on disk meanwhile
  // is left for the user to settle first.
  const saveRef = useRef(save);
  useEffect(() => {
    saveRef.current = save;
  });
  useLayoutEffect(() => {
    latest.current = { state, deleting };
  }, [state, deleting]);

  // Closing the file, or opening another, saves what the pause in typing had not saved yet. Edits
  // that cannot be written now, or that wait for the user's choice, are there when it opens again.
  useEffect(() => {
    movedTo.current = null;
    deleted.current = false;
    takeMove(workspaceId, path);
    return () => {
      const { state: last, deleting: beingDeleted } = latest.current;
      const moved = movedTo.current ?? takeMove(workspaceId, path);
      if (!disk || !last || deleted.current) return;
      const writing = writingText.current;
      if (!isDirty(last) && (writing ?? last.draft) === last.draft) return;
      // A save under way decides what will be on disk, also when the user has since taken that text back.
      const left = writing !== null && writing !== last.draft ? { ...last, saved: writing } : last;
      keepUnsaved(workspaceId, moved ?? path, left);
      if (left.conflict !== null || beingDeleted) return;
      const writeTo = async (target: string) => {
        const earlier = writesEnded(workspaceId, path);
        const result = await writeInTurn(workspaceId, target, () =>
          earlier.then(() => disk.write(workspaceId, target, left.draft)),
        );
        if (!result?.success) throw new Error(result?.error);
        forgetUnsaved(workspaceId, target, left);
      };
      // Until a rename has ended, a write to the old name could bring the old file back.
      const afterRename = async () => {
        await renameEnds.current;
        const target = takeMove(workspaceId, path) ?? path;
        if (isKept(workspaceId, target, left)) await writeTo(target);
      };
      void (renameEnds.current && !moved ? afterRename() : writeTo(moved ?? path)).catch((error: unknown) =>
        logSwallow("canvas", error, "the edits wait until the file is opened again"),
      );
    };
  }, [disk, workspaceId, path]);

  const canAutosave = dirty && state?.conflict === null && !saving && !deleting && !moving;
  useEffect(() => {
    if (!canAutosave) return;
    const timer = window.setTimeout(() => void saveRef.current(), AUTOSAVE_MS);
    return () => window.clearTimeout(timer);
  }, [canAutosave, state?.draft]);

  // A reload writes what the pause in typing had not, and is held back by edits that cannot be written.
  useEffect(() => {
    const unwritten = () => {
      const { state: last } = latest.current;
      return last !== null && isDirty(last) ? last : null;
    };
    const rendered = () => new Promise((resolve) => setTimeout(resolve, 0));
    return holdReload({
      list: () => (unwritten() ? ["text"] : []),
      save: async () => {
        await writesEnded(workspaceId, path);
        await rendered();
        if (unwritten()?.conflict !== null) return;
        await saveRef.current();
        await rendered();
      },
    });
  }, [workspaceId, path]);

  const copy = async (text: string) => setCopyProblem((await copyText(text)) ? null : t("exportCopyFailed"));

  /** Writes what the editor shows, unsaved edits included. The open file stays the one being edited. */
  const saveAs = async (text: string) => {
    if (!disk) return;
    setSavedCopy(null);
    const result = await disk.saveCopy(baseName(path), text);
    setCopyProblem(result.success ? null : t("canvasCopyNotSaved").replace("{reason}", () => backendError(result.error)));
    setSavedCopy(result.file ?? null);
  };

  const menuItems: MenuEntry[] = [
    ...(isMarkdown || isSvg
      ? ([
          {
            id: "edit",
            label: t(source ? "source" : "edit"),
            checked: activeMode === "edit",
            onSelect: () => setViewMode("edit"),
          },
          {
            id: "preview",
            label: t("preview"),
            checked: activeMode === "preview",
            onSelect: () => setViewMode("preview"),
          },
          { type: "separator", id: "sep-view" },
        ] as MenuEntry[])
      : []),
    ...(isHtml && !source
      ? [
          {
            id: "browser",
            label: t("openInBrowser"),
            icon: <Icon name="globe-simple" size={16} />,
            onSelect: () => {
              if (onOpenBrowser) onOpenBrowser(path);
              else openOutside(path, workspaceId);
            },
          } as MenuEntry,
        ]
      : []),
    ...(allowExternal && !source
      ? [
          {
            id: "open",
            label: t("openFile"),
            icon: <Icon name="arrow-square-out" size={16} />,
            onSelect: () => openOutside(path, workspaceId),
          } as MenuEntry,
        ]
      : []),
    ...(state && (!isImage || isSvg) && !isMedia
      ? [
          {
            id: "copy",
            label: t("copy"),
            icon: <Icon name="copy" size={16} />,
            onSelect: () => void copy(state.draft),
          } as MenuEntry,
        ]
      : []),
    // Text read with losses must not be written anywhere.
    ...(state && (!isImage || isSvg) && !isMedia && !notUtf8 && !source
      ? [
          {
            id: "save-as",
            label: t("canvasSaveAs"),
            icon: <Icon name="floppy-disk" size={16} />,
            onSelect: () => void saveAs(state.draft),
          } as MenuEntry,
        ]
      : []),
    ...(onRename
      ? [
          {
            id: "rename",
            label: t("rename"),
            icon: <Icon name="pencil-simple" size={16} />,
            onSelect: () => {
              setRenameDraft(baseName(path));
              setRenaming(true);
            },
          } as MenuEntry,
        ]
      : []),
    ...(onDelete
      ? [
          {
            id: "delete",
            label: t("delete"),
            icon: <Icon name="trash" size={16} />,
            danger: true,
            onSelect: () => setConfirmDelete(true),
          } as MenuEntry,
        ]
      : []),
  ];

  const commitRename = async () => {
    setRenaming(false);
    if (!onRename || !renameDraft.trim() || renameDraft === baseName(path)) return;
    const rename = async () => {
      // The edits go to disk first, so they move with the file.
      if (canAutosave) await save();
      else if (saving) await writesEnded(workspaceId, path);
      // Until the file has its new name, a save would write to the old one.
      setMoving(true);
      await onRename(renameDraft);
    };
    const renamed = rename();
    renameEnds.current = Promise.allSettled([renamed]);
    try {
      await renamed;
    } finally {
      renameEnds.current = null;
      setMoving(false);
    }
  };

  const deleteFile = async () => {
    if (!onDelete) return;
    setConfirmDelete(false);
    setDeleting(true);
    try {
      // A save that lands after the deletion would bring the file back.
      await writesEnded(workspaceId, path);
      deleted.current = await onDelete();
      if (deleted.current) forgetUnsaved(workspaceId, path);
    } catch (error) {
      logSwallow("canvas", error, "the file and its edits stay");
    } finally {
      // After a deletion the host closes the file, and nothing may save it until then.
      if (!deleted.current) setDeleting(false);
    }
  };

  return (
    <div dir="ltr" className="relative flex h-full min-w-0 flex-col bg-surface-canvas">
      {menuItems.length > 0 && (
      <div className="absolute right-3 top-2 z-10">
        <Menu
          label={t("more")}
          align="end"
          items={menuItems}
          trigger={(props) => (
            <button
              type="button"
              {...props}
              title={t("more")}
              aria-label={t("more")}
              className="rounded-xs bg-transparent p-1.5 text-text-tertiary hover:bg-surface-raised hover:text-text-primary"
            >
              <Icon name="dots-three" size={16} />
            </button>
          )}
        />
      </div>
      )}

      {renaming && (
        <div className="absolute left-3 top-2 z-10 w-56">
          <input
            autoFocus
            value={renameDraft}
            onChange={(e) => setRenameDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") void commitRename();
              else if (e.key === "Escape") {
                // Taken here, or it would stop the running answer too.
                e.preventDefault();
                e.stopPropagation();
                setRenaming(false);
              }
            }}
            onBlur={() => void commitRename()}
            aria-label={t("rename")}
            className="w-full rounded-xs border border-rule-control bg-surface-base px-2 py-0.5 text-sm font-medium outline-none text-text-primary"
          />
        </div>
      )}

      {onDelete && confirmDelete && (
        <ConfirmDialog
          title={t("deleteFileTitle").replace("{name}", baseName(path))}
          body={t("deleteFileBody")}
          confirmLabel={t("delete")}
          cancelLabel={t("cancel")}
          onCancel={() => setConfirmDelete(false)}
          onConfirm={() => void deleteFile()}
        />
      )}

      {state?.conflict !== null && state?.conflict !== undefined && (
        <div
          role="alert"
          className="flex flex-wrap items-center gap-2 border-b border-rule bg-surface-raised px-3 py-2 text-xs"
        >
          <span className="flex-1 text-text-tertiary">{t("canvasChangedOnDisk")}</span>
          <button
            onClick={() => setState((previous) => (previous ? takeTheirs(previous) : previous))}
            className="rounded-lg px-2 py-1 font-medium hover:bg-surface-raised"
          >
            {t("canvasTakeTheirs")}
          </button>
          <button
            onClick={() => setState((previous) => (previous ? keepMine(previous) : previous))}
            className="rounded-lg px-2 py-1 font-medium hover:bg-surface-raised"
          >
            {t("canvasKeepMine")}
          </button>
        </div>
      )}

      {problem && <p className="px-3 py-2 text-xs text-danger">{problem}</p>}
      {copyProblem && <p className="px-3 py-2 text-xs text-danger">{copyProblem}</p>}
      {savedCopy && (
        <Toast
          open
          onClose={closeSavedCopy}
          duration={8000}
          title={t("canvasCopySaved").replace("{name}", () => baseName(savedCopy))}
          action={{ label: t("showInFolder"), onClick: () => void window.draggy?.revealCreatedFile(savedCopy) }}
        />
      )}
      {notUtf8 && !problem && (
        <p role="status" className="px-3 py-2 pr-12 text-xs text-text-secondary">
          {t("canvasOnlyRead")}
        </p>
      )}

      {isPdf ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-3 p-6 bg-surface-base text-text-secondary">
          <Icon name="file-text" size={32} className="text-text-tertiary" />
          <span className="text-xs">{baseName(path)}</span>
          {source ? (
            <span className="text-xs text-text-tertiary">{t("canvasCouldNotOpen")}</span>
          ) : (
            <button
              type="button"
              onClick={() => openOutside(path, workspaceId)}
              className="rounded-sm border border-rule-control px-3 h-7 text-xs text-text-primary hover:bg-surface-raised cursor-pointer"
            >
              {t("openInEditor")}
            </button>
          )}
        </div>
      ) : isMedia ? (
        <div className="flex flex-1 items-center justify-center p-6 bg-surface-base">
          {!imageDataUrl ? (
            !problem && <Icon name="circle-notch" size={20} className="animate-spin text-text-tertiary" />
          ) : /\.(mp4|webm|mov)$/i.test(path) ? (
            <video controls src={imageDataUrl} className="max-w-full max-h-full rounded-sm" />
          ) : (
            <audio controls src={imageDataUrl} className="w-80 max-w-full" />
          )}
        </div>
      ) : isImage && (!isSvg || activeMode === "preview") ? (
        <div className="relative flex flex-1 flex-col items-center justify-center overflow-auto p-4 select-none bg-surface-canvas">
          <div
            className="relative flex max-h-full max-w-full items-center justify-center rounded-sm border border-rule p-2 overflow-hidden"
            style={{
              backgroundImage:
                "linear-gradient(45deg, var(--surface-raised) 25%, transparent 25%), linear-gradient(-45deg, var(--surface-raised) 25%, transparent 25%), linear-gradient(45deg, transparent 75%, var(--surface-raised) 75%), linear-gradient(-45deg, transparent 75%, var(--surface-raised) 75%)",
              backgroundSize: "16px 16px",
              backgroundPosition: "0 0, 0 8px, 8px -8px, -8px 0px",
            }}
          >
            {imageDataUrl ? (
              <img
                src={imageDataUrl}
                alt={baseName(path)}
                style={{
                  transform: `scale(${zoom})`,
                  transformOrigin: "center center",
                  transition: "transform 0.15s ease-out",
                }}
                className="max-h-[70vh] max-w-full object-contain rounded"
                onLoad={(e) => {
                  setImageDimensions({
                    width: e.currentTarget.naturalWidth,
                    height: e.currentTarget.naturalHeight,
                  });
                }}
              />
            ) : (
              <Icon name="circle-notch" size={20} className="animate-spin text-text-tertiary" />
            )}
          </div>
          <div className="mt-3 flex items-center gap-2 rounded-xl border border-rule bg-surface-base px-3 py-1 text-xs font-medium text-text-secondary">
            <button
              type="button"
              onClick={() => setZoom((z) => Math.max(0.25, Number((z - 0.25).toFixed(2))))}
              className="hover:text-text-primary px-1"
              title={t("zoomOut")}
              aria-label={t("zoomOut")}
            >
              -
            </button>
            <span className="min-w-[3.5rem] text-center font-mono">{Math.round(zoom * 100)}%</span>
            <button
              type="button"
              onClick={() => setZoom((z) => Math.min(4, Number((z + 0.25).toFixed(2))))}
              className="hover:text-text-primary px-1"
              title={t("zoomIn")}
              aria-label={t("zoomIn")}
            >
              +
            </button>
            {zoom !== 1 && (
              <button
                type="button"
                onClick={() => setZoom(1)}
                className="ml-1 text-[0.6875rem] hover:text-text-primary underline"
              >
                {t("resetZoom")}
              </button>
            )}
          </div>
        </div>
      ) : state ? (
        activeMode === "preview" && isMarkdown ? (
          <div className="flex-1 overflow-y-auto p-6 bg-surface-canvas text-text-primary markdown-body max-w-none">
            <ReactMarkdown
              remarkPlugins={DOCUMENT_REMARK_PLUGINS}
              rehypePlugins={REHYPE_PLUGINS}
              components={MARKDOWN_COMPONENTS}
            >
              {state.draft}
            </ReactMarkdown>
          </div>
        ) : (
          <div
            data-code-scroller
            className={`min-h-0 flex-1 overflow-y-auto overflow-x-hidden font-mono text-[0.8125rem] leading-5 text-text-primary ${
              isCode ? "bg-surface-base" : "bg-surface-canvas"
            }`}
          >
            <div className="flex min-h-full items-stretch">
              <div
                aria-hidden="true"
                className="flex-shrink-0 select-none text-right text-text-tertiary border-r border-rule bg-surface-canvas"
                style={{ minWidth: "3.5rem", padding: "12px 8px 12px 12px" }}
              >
                {/* Holds the gutter as wide as its longest number; the numbers themselves stand beside their lines. */}
                <span className="invisible">{lineCount(shown)}</span>
              </div>
              <div className="relative min-w-0 flex-1">
                <div
                  aria-hidden="true"
                  className={`pointer-events-none select-none ${isCode ? "" : "invisible"}`}
                  style={CODE_BOX}
                >
                  <CodeLayer text={shown} language={isCode ? prismLanguageOf(path) : null} />
                </div>
                <textarea
                  ref={textareaRef}
                  value={shown}
                  onChange={(event) => {
                    const typed = event.target.value;
                    setState((previous) =>
                      previous ? { ...previous, draft: typedInto(previous.draft, typed) } : previous,
                    );
                  }}
                  onKeyDown={onKeyDown}
                  readOnly={notUtf8 || Boolean(source)}
                  spellCheck={false}
                  wrap="soft"
                  aria-label={baseName(path)}
                  className={`absolute inset-0 h-full w-full resize-none overflow-hidden border-0 bg-transparent font-mono outline-none ${
                    isCode ? "code-editor-textarea" : "text-text-primary caret-text-primary"
                  }`}
                  style={CODE_BOX}
                />
              </div>
            </div>
          </div>
        )
      ) : (
        !problem && (
          <div className="flex flex-1 items-center justify-center">
            <Icon name="circle-notch" size={20} className="animate-spin text-text-tertiary" />
          </div>
        )
      )}
    </div>
  );
}

import { useState } from "react";
import type { DragEventHandler, ReactNode } from "react";
import { counted } from "../onboarding/text";
import { Choice } from "../onboarding/steps/Choice";
import { ConfirmDialog } from "../settings/Controls";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { Icon } from "../ui/icons/Icon";
import { IconButton } from "../ui/IconButton";
import { Menu } from "../ui/Menu";
import { composing } from "../ui/shortcuts";
import type { Workspace } from "../types";

/** Where a dragged chat would land. */
export const DROP_MARK = "bg-surface-raised/60 ring-1 ring-inset ring-rule";

interface DropTarget {
  onDragOver: DragEventHandler;
  onDragLeave: DragEventHandler;
  onDrop: DragEventHandler;
}

interface ChatProjectsProps {
  projects: Workspace[];
  /** Those the list shows, which a filter can make fewer. */
  listed: Workspace[];
  /** The project whose page is on screen, with no chat open. */
  shownId: string | null;
  isOpen: (id: string) => boolean;
  onToggle: (id: string) => void;
  /** The project's chats, drawn like every other row. */
  rowsOf: (id: string) => ReactNode;
  /** What a folded project has to tell of its chats, such as one that waits for an answer. */
  markOf: (id: string) => ReactNode;
  onShow: (id: string) => void;
  dropTarget: (projectId: string) => DropTarget;
  /** The project a dragged chat is over. */
  dropId: string | null;
  /** Set while a project is being picked for a chat, with the one the chat is in. */
  moving: { from: string | null } | null;
  onMove: (projectId: string) => void;
  onMoveCancelled: () => void;
  chatCount: (id: string) => number;
  onDelete?: (id: string, withChats: boolean) => void;
  /** Makes a project, and moves the chat into it that one is being picked for. */
  onCreate: (name: string) => void;
  onRename: (id: string, name: string) => void;
  t: (key: string) => string;
}

/** Asks for the name of a new project, or for another name of the one given. */
export function ProjectNameDialog({
  project,
  onClose,
  onSave,
  t,
}: {
  project: Workspace | null;
  onClose: () => void;
  onSave: (name: string) => void;
  t: (key: string) => string;
}) {
  const [draft, setDraft] = useState(project?.name ?? "");
  const save = () => {
    const name = draft.trim();
    if (!name) return;
    onSave(name);
    onClose();
  };
  return (
    <Dialog
      open
      onClose={onClose}
      title={project ? t("rename") : t("newProject")}
      description={project ? undefined : t("newChatProjectHint")}
      closeLabel={t("closeDialog")}
      width={380}
      actions={
        <>
          <Button variant="secondary" onClick={onClose}>
            {t("cancel")}
          </Button>
          <Button onClick={save} disabled={!draft.trim()}>
            {t("save")}
          </Button>
        </>
      }
    >
      <input
        data-autofocus
        value={draft}
        aria-label={t("projectName")}
        placeholder={t("projectName")}
        onChange={(event) => setDraft(event.target.value)}
        onKeyDown={(event) => {
          if (event.key !== "Enter" || composing(event)) return;
          // The focus goes back to a button during this press, and Enter would then click it.
          event.preventDefault();
          save();
        }}
        className="w-full h-9 px-3 rounded-sm bg-surface-tint border border-rule text-[0.875rem] text-text-primary placeholder:text-text-tertiary outline-none focus:border-rule-control"
      />
    </Dialog>
  );
}

/** The projects in Chat's sidebar: the name opens the project's page, the caret unfolds its chats. */
export function ChatProjects({
  projects,
  listed,
  shownId,
  isOpen,
  onToggle,
  rowsOf,
  markOf,
  onShow,
  dropTarget,
  dropId,
  moving,
  onMove,
  onMoveCancelled,
  chatCount,
  onDelete,
  onCreate,
  onRename,
  t,
}: ChatProjectsProps) {
  /** The dialog for a name: "new", or the project it renames. */
  const [naming, setNaming] = useState<"new" | Workspace | null>(null);
  const [menuFor, setMenuFor] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<{ project: Workspace; withChats: boolean } | null>(null);
  const deletingCount = deleting ? chatCount(deleting.project.id) : 0;

  return (
    <div className="space-y-0.5">
      <div className="flex items-center justify-between gap-1 ps-2 text-xs font-medium text-text-tertiary">
        <span className="flex-1 min-w-0 truncate">{t("projects")}</span>
        <IconButton name="plus" label={t("newProject")} size="sm" onClick={() => setNaming("new")} />
      </div>
      {listed.map((project) => {
        const open = isOpen(project.id);
        const shown = project.id === shownId;
        return (
          <div key={project.id} {...dropTarget(project.id)} className={`space-y-0.5 rounded-sm ${dropId === project.id ? DROP_MARK : ""}`}>
            <div
              onContextMenu={(event) => {
                event.preventDefault();
                setMenuFor(project.id);
              }}
              className={`group relative flex items-center h-8 rounded-sm text-[0.8125rem] text-text-primary select-none transition-colors duration-120 ${
                shown ? "bg-surface-raised" : "hover:bg-surface-raised/60"
              }`}
            >
              <button
                type="button"
                aria-expanded={open}
                aria-label={t("projectChats").replace("{name}", () => project.name)}
                onClick={() => onToggle(project.id)}
                className="flex h-full w-6 shrink-0 items-center ps-2 rounded-sm text-text-tertiary hover:text-text-primary cursor-pointer outline-none focus-visible:ring-1 focus-visible:ring-focus"
              >
                <Icon name={open ? "caret-down" : "caret-right"} size={12} />
              </button>
              <button
                type="button"
                aria-current={shown ? "page" : undefined}
                onClick={() => onShow(project.id)}
                className={`flex-1 min-w-0 h-full flex items-center gap-2 rounded-sm text-start cursor-pointer outline-none focus-visible:ring-1 focus-visible:ring-focus ${
                  menuFor === project.id ? "pe-7" : "pe-1 group-hover:pe-7 group-has-[[aria-haspopup]:focus-visible]:pe-7"
                }`}
              >
                <Icon name="folder-simple" size={16} className="shrink-0 text-text-secondary" />
                <span className="truncate flex-1 min-w-0">{project.name}</span>
                {!open && markOf(project.id)}
              </button>
              {/* Over the end of the name, which steps aside only while the button shows. */}
              <div className="absolute inset-y-0 end-0 flex items-center">
                <Menu
                  label={t("projectActions")}
                  align="end"
                  open={menuFor === project.id}
                  onOpenChange={(next) => setMenuFor(next ? project.id : null)}
                  items={[
                    {
                      id: "rename",
                      label: t("rename"),
                      icon: <Icon name="pencil-simple" size={16} />,
                      onSelect: () => setNaming(project),
                    },
                    ...(onDelete
                      ? [
                          {
                            id: "delete",
                            label: t("deleteProject"),
                            icon: <Icon name="trash" size={16} />,
                            danger: true,
                            onSelect: () => setDeleting({ project, withChats: false }),
                          },
                        ]
                      : []),
                  ]}
                  trigger={(props) => (
                    <button
                      {...props}
                      type="button"
                      title={t("projectActions")}
                      aria-label={t("projectActions")}
                      className={`grid size-6 place-items-center me-1 shrink-0 rounded-xs hover:text-text-primary cursor-pointer outline-none focus-visible:ring-1 focus-visible:ring-focus ${
                        menuFor === project.id ? "opacity-100" : "opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
                      }`}
                    >
                      <Icon name="dots-three" size={14} />
                    </button>
                  )}
                />
              </div>
            </div>
            {open && <div className="ps-1.5 space-y-0.5 border-s border-rule ms-3.5">{rowsOf(project.id)}</div>}
          </div>
        );
      })}
      <Dialog
        open={moving !== null && naming === null}
        onClose={onMoveCancelled}
        title={t("moveToProject")}
        description={projects.length === 0 ? t("newChatProjectHint") : undefined}
        closeLabel={t("closeDialog")}
        width={320}
        actions={
          <Button variant="secondary" onClick={() => setNaming("new")}>
            {t("newProject")}
          </Button>
        }
      >
        {projects.length > 0 && (
          <div role="group" aria-label={t("moveToProject")} className="flex flex-col gap-0.5">
            {projects.map((project) => {
              const current = moving?.from === project.id;
              return (
                <button
                  key={project.id}
                  type="button"
                  aria-pressed={current}
                  onClick={() => onMove(project.id)}
                  className="flex items-center gap-2 h-8 px-2 rounded-sm text-start text-[0.8125rem] text-text-primary hover:bg-surface-raised cursor-pointer"
                >
                  <span className="flex-1 min-w-0 truncate">{project.name}</span>
                  {current && <Icon name="check" size={14} />}
                </button>
              );
            })}
          </div>
        )}
      </Dialog>
      {deleting && (
        <ConfirmDialog
          title={t("deleteServerTitle").replace("{name}", () => deleting.project.name)}
          body={t("deleteProjectBody")}
          confirmLabel={deleting.withChats ? t("deleteProjectAndChats") : t("deleteProject")}
          cancelLabel={t("cancel")}
          onCancel={() => setDeleting(null)}
          onConfirm={() => {
            setDeleting(null);
            onDelete?.(deleting.project.id, deleting.withChats);
          }}
        >
          {deletingCount > 0 && (
            <div role="radiogroup" aria-label={t("defaultWorkspace")} className="space-y-2">
              <Choice selected={!deleting.withChats} onSelect={() => setDeleting({ ...deleting, withChats: false })} title={t("keepProjectChats")}>
                {counted(deletingCount, t("chatsGoBack_one"), t("chatsGoBack_other"))}
              </Choice>
              <Choice selected={deleting.withChats} onSelect={() => setDeleting({ ...deleting, withChats: true })} title={t("deleteProjectChats")}>
                {counted(deletingCount, t("chatsDeleted_one"), t("chatsDeleted_other"))}
              </Choice>
            </div>
          )}
        </ConfirmDialog>
      )}
      {naming && (
        <ProjectNameDialog
          project={naming === "new" ? null : naming}
          onClose={() => setNaming(null)}
          onSave={(name) => (naming === "new" ? onCreate(name) : onRename(naming.id, name))}
          t={t}
        />
      )}
    </div>
  );
}

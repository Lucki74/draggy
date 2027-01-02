import { useRef, useState } from "react";
import type { DragEvent, ReactNode } from "react";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { DropOverlay } from "../ui/DropOverlay";
import { shortAge } from "../remote/ui/words";
import { ProjectFiles, type ProjectFilesHandle } from "./ProjectFiles";
import type { AppSettings, ChatSession, Workspace } from "../types";

export interface ProjectPage {
  project: Workspace;
  /** The project's chats, newest first. */
  chats: ChatSession[];
  onOpenChat: (id: string) => void;
  onInstructions: (text: string) => void;
  model: string;
  fixedContext: AppSettings["fixedContextSize"];
  embedModel: string;
  libraryOn: boolean;
  /** The search can now look through more, or fewer, of the project's files. */
  onFilesIndexed: () => void;
}

/** A Chat project's page: its name, the message box, its instructions, its files and its chats. A message sent here starts a chat in it. */
export function ProjectHome({ page, composer, t }: { page: ProjectPage; composer: ReactNode; t: (key: string) => string }) {
  const { project, chats, onOpenChat, onInstructions } = page;
  const instructions = project.settings.instructions ?? "";
  const [draft, setDraft] = useState<string | null>(null);
  const [now] = useState(() => Date.now());
  const files = useRef<ProjectFilesHandle>(null);
  const [dropping, setDropping] = useState(false);

  /** On this page every dropped file goes to the project, also over the message box, as the overlay says. */
  const takeFiles = (event: DragEvent) => {
    if (!event.dataTransfer.types.includes("Files")) return false;
    event.preventDefault();
    event.stopPropagation();
    return true;
  };

  return (
    <div
      className="relative flex flex-1 min-h-0 flex-col"
      onDragOverCapture={(event) => {
        if (takeFiles(event)) setDropping(true);
      }}
      onDragLeave={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDropping(false);
      }}
      onDropCapture={(event) => {
        if (!takeFiles(event)) return;
        setDropping(false);
        files.current?.add([...event.dataTransfer.files]);
      }}
    >
      <DropOverlay open={dropping} label={t("dropProjectFiles")} />
      {/* A new project has room to spare. One with chats shows them without scrolling. */}
      <div data-project-home className={`flex-1 min-h-0 overflow-y-auto px-4 pb-8 ${chats.length ? "pt-8" : "pt-[12vh]"} [@media(max-height:560px)]:pt-6`}>
        <div className="mx-auto w-full max-w-[720px]">
          <h1 className="mb-6 display-line text-[2rem] leading-10 font-semibold tracking-[-0.01em] text-text-primary break-words">{project.name}</h1>
          {composer}

          <div className="@container mt-8">
            <div className="grid gap-x-8 gap-y-4 border-t border-rule pt-4 @xl:grid-cols-2">
              <section aria-labelledby="project-instructions" className="min-w-0">
                <div className="flex items-start gap-4">
                  <div className="min-w-0 flex-1">
                    <h2 id="project-instructions" className="text-[0.875rem] leading-5 font-medium text-text-primary">
                      {t("projectInstructions")}
                    </h2>
                    <p className={`mt-1 text-[0.8125rem] leading-5 text-text-secondary ${instructions ? "line-clamp-3 whitespace-pre-line break-words" : ""}`}>
                      {instructions || t("projectInstructionsHint")}
                    </p>
                  </div>
                  <Button
                    variant="secondary"
                    size="dense"
                    aria-label={instructions ? `${t("edit")} ${t("projectInstructions")}` : undefined}
                    onClick={() => setDraft(instructions)}
                  >
                    {instructions ? t("edit") : t("addInstruction")}
                  </Button>
                </div>
              </section>
              <ProjectFiles
                ref={files}
                projectId={project.id}
                model={page.model}
                fixedContext={page.fixedContext}
                embedModel={page.embedModel}
                libraryOn={page.libraryOn}
                onIndexed={page.onFilesIndexed}
                t={t}
              />
            </div>
          </div>

          <section aria-labelledby="project-chats" className="mt-4 border-t border-rule pt-4">
            <h2 id="project-chats" className="text-[0.875rem] leading-5 font-medium text-text-primary">
              {t("defaultWorkspace")}
            </h2>
            {chats.length === 0 ? (
              <p className="mt-1 text-[0.8125rem] leading-5 text-text-secondary">{t("projectChatsHint")}</p>
            ) : (
              <ul className="mt-2">
                {chats.map((chat) => (
                  <li key={chat.id}>
                    <button
                      type="button"
                      onClick={() => onOpenChat(chat.id)}
                      className="-mx-2 w-[calc(100%+1rem)] flex items-center gap-4 h-9 px-2 rounded-sm text-start text-[0.875rem] text-text-primary cursor-pointer outline-none hover:bg-surface-raised focus-visible:ring-1 focus-visible:ring-focus"
                    >
                      <span className="min-w-0 flex-1 truncate">{chat.title || t("newDiscussion")}</span>
                      <span className="shrink-0 text-[0.75rem] tabular-nums text-text-tertiary">{shortAge(chat.updatedAt, now)}</span>
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </section>
        </div>

        <Dialog
          open={draft !== null}
          onClose={() => setDraft(null)}
          title={t("projectInstructions")}
          description={t("projectInstructionsHint")}
          closeLabel={t("closeDialog")}
          width={560}
          scrimCloses={draft === instructions}
          actions={
            <>
              <Button variant="secondary" onClick={() => setDraft(null)}>
                {t("cancel")}
              </Button>
              <Button
                onClick={() => {
                  onInstructions(draft ?? "");
                  setDraft(null);
                }}
              >
                {t("save")}
              </Button>
            </>
          }
        >
          <textarea
            data-autofocus
            rows={8}
            value={draft ?? ""}
            aria-label={t("projectInstructions")}
            onChange={(event) => setDraft(event.target.value)}
            className="w-full resize-y rounded-sm bg-surface-tint border border-rule px-3 py-2 text-[0.875rem] leading-6 text-text-primary outline-none focus:border-rule-control"
          />
        </Dialog>
      </div>
    </div>
  );
}

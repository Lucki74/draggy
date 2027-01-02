import { useCallback, useEffect, useImperativeHandle, useState } from "react";
import type { Ref } from "react";
import { tooLargeText } from "../chat/attachmentRefusal";
import { formatBytes } from "../formatBytes";
import { logRendererError, swallowed } from "../logger";
import { getModelInfo } from "../llama";
import { fill } from "../onboarding/text";
import { filesWindow, type FileRefusal, type ProjectFile } from "../project/projectFiles";
import { ConfirmDialog } from "../settings/Controls";
import PullProgress from "../settings/PullProgress";
import { useFolderIndex } from "../settings/useFolderIndex";
import { useModelManager } from "../settings/useModelManager";
import { Button } from "../ui/Button";
import { Icon } from "../ui/icons/Icon";
import { IconButton } from "../ui/IconButton";
import { ProgressLine } from "../ui/ProgressLine";
import type { AppSettings } from "../types";

/** What the page hands in: files dropped anywhere on it. */
export interface ProjectFilesHandle {
  add: (files: File[]) => void;
}

interface ProjectFilesProps {
  ref: Ref<ProjectFilesHandle>;
  projectId: string;
  /** The model a chat started here runs on. Its context decides which files are sent whole. */
  model: string;
  fixedContext: AppSettings["fixedContextSize"];
  embedModel: string;
  /** The Library's switch in Settings. With it off nothing is looked up. */
  libraryOn: boolean;
  /** The search can now look through more, or fewer, files. */
  onIndexed: () => void;
  t: (key: string) => string;
}

const REFUSALS: Record<Exclude<FileRefusal, "size">, string> = {
  type: "unsupportedFile",
  count: "projectFilesFull",
  empty: "projectFileEmpty",
};

/** The most one file may hold, as in `folder.rs`. Checked before reading, so a huge file is refused at once. */
const MAX_FILE_BYTES = 20 * 1024 * 1024;

/** A file to add. Its contents are null when they could not be read. */
interface PickedFile {
  name: string;
  size: number;
  read: () => Promise<string | null>;
}

async function base64Of(file: File): Promise<string> {
  const url = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result as string);
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(file);
  });
  return url.slice(url.indexOf(",") + 1);
}

/** The files of a project in Chat. Short ones go to the model whole, the others are looked up when needed. */
export function ProjectFiles({ ref, projectId, model, fixedContext, embedModel, libraryOn, onIndexed, t }: ProjectFilesProps) {
  const [files, setFiles] = useState<ProjectFile[]>([]);
  const [folder, setFolder] = useState("");
  const [refused, setRefused] = useState<string[]>([]);
  const [removing, setRemoving] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const manager = useModelManager();
  const api = window.draggy?.projectFiles;

  const refresh = useCallback(
    () =>
      getModelInfo(model)
        .catch(swallowed("project", "model info is optional", null))
        .then((info) => api?.list(projectId, filesWindow(model, info?.contextLength ?? null, fixedContext)))
        .then((listed) => {
          if (!listed?.success) return null;
          setFiles(listed.files ?? []);
          setFolder(listed.folder ?? "");
          return listed;
        }, swallowed("project", "the main process already logged this call")),
    [api, projectId, model, fixedContext],
  );

  const indexed = useCallback(() => {
    void refresh();
    onIndexed();
  }, [refresh, onIndexed]);
  const { index, progress, error, download, pull } = useFolderIndex({ workspaceId: projectId, manager, embedModel, onIndexed: indexed, t });

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const addOne = async (to: NonNullable<typeof api>, file: PickedFile): Promise<FileRefusal | "failed" | null> => {
    const data = await file.read();
    if (data === null) return "failed";
    const added = await to.add(projectId, file.name, data);
    return added.success ? null : (added.refused ?? "failed");
  };

  /** Adds one file after the other, then has the long ones indexed, unless that takes a download first. */
  const add = async (picked: PickedFile[]) => {
    if (!api || picked.length === 0) return;
    setAdding(true);
    const problems: string[] = [];
    for (const file of picked) {
      try {
        const refused = file.size > MAX_FILE_BYTES ? "size" : await addOne(api, file);
        if (refused === "size") {
          problems.push(tooLargeText(file, MAX_FILE_BYTES, t("documentTooLarge")));
        } else if (refused) problems.push(`${file.name} - ${t(refused === "failed" ? "projectFileNotAdded" : REFUSALS[refused])}`);
      } catch (failure) {
        logRendererError("project", "a file could not be added", failure);
        problems.push(`${file.name} - ${t("projectFileNotAdded")}`);
      }
    }
    setRefused(problems);
    const listed = await refresh();
    setAdding(false);
    if (libraryOn && !download && listed?.folder && listed.files?.some((file) => !file.whole && !file.searchable && !file.unreadable)) await index(listed.folder);
  };

  useImperativeHandle(ref, () => ({
    add: (dropped) => void add(dropped.map((file) => ({ name: file.name, size: file.size, read: () => base64Of(file) }))),
  }));

  const pick = async () => {
    const picker = window.draggy?.video;
    const picked = await picker?.pick().catch((failure: unknown) => {
      logRendererError("project", "file picker failed", failure);
      return { success: false as const, cancelled: false };
    });
    if (!picker || !picked) return;
    const contentsOf = async (path: string) => {
      const read = await picker.readPicked(path);
      return read.success ? read.data : null;
    };
    if (picked.success) await add(picked.files.map(({ path, name, size }) => ({ name, size, read: () => contentsOf(path) })));
    else if (!picked.cancelled) setRefused([t("filePickerFailed")]);
  };

  const remove = async (name: string) => {
    setRemoving(null);
    const removed = await api?.remove(projectId, name).catch(swallowed("project", "the main process already logged this call"));
    setRefused(removed?.success ? [] : [`${name} - ${t("projectFileNotRemoved")}`]);
    indexed();
  };

  const noteFor = (file: ProjectFile) => {
    if (file.unreadable) return t("projectFileUnreadable");
    if (!file.whole && !(file.searchable && libraryOn)) return t("projectFileUnread");
    if (file.cut) return t("projectFileCut");
    return file.whole ? "" : t("projectFileSearched");
  };
  const waiting = files.some((file) => !file.whole && !file.searchable && !file.unreadable);
  const problems = [...refused, ...(error ? [error] : [])];

  return (
    <section aria-labelledby="project-files" className="min-w-0">
      <div className="flex items-start gap-4">
        <div className="min-w-0 flex-1">
          <h2 id="project-files" className="text-[0.875rem] leading-5 font-medium text-text-primary">
            {t("projectFiles")}
          </h2>
          {files.length === 0 && <p className="mt-1 text-[0.8125rem] leading-5 text-text-secondary">{t("projectFilesHint")}</p>}
        </div>
        <Button variant="secondary" size="dense" loading={adding} onClick={() => void pick()}>
          {t("addFiles")}
        </Button>
      </div>

      {files.length > 0 && (
        <ul className="mt-1 max-h-[6.125rem] overflow-y-auto">
          {files.map((file) => (
            <li key={file.name} className="group flex h-7 items-center gap-2 text-[0.8125rem] text-text-secondary">
              <Icon name="file-text" size={14} className="shrink-0 text-text-tertiary" />
              <span className="min-w-0 flex-1 truncate" title={file.name}>
                {file.name}
              </span>
              <span className="shrink-0 text-[0.75rem] text-text-tertiary">{noteFor(file)}</span>
              <span className="opacity-0 group-hover:opacity-100 focus-within:opacity-100">
                <IconButton name="x" size="sm" label={`${t("remove")} ${file.name}`} onClick={() => setRemoving(file.name)} />
              </span>
            </li>
          ))}
        </ul>
      )}

      {pull ? (
        <PullProgress state={pull} t={t} />
      ) : progress ? (
        <ProgressLine className="mt-2" progress={progress.total > 0 ? progress.current / progress.total : undefined} label={t("indexing")} />
      ) : !libraryOn && files.some((file) => !file.whole && !file.unreadable) ? (
        <p className="mt-1 text-[0.75rem] leading-4 text-text-secondary">{t("projectFilesLibraryOff")}</p>
      ) : (
        waiting && (
          <div className="mt-1 flex items-center gap-3">
            <p className="min-w-0 flex-1 text-[0.75rem] leading-4 text-text-secondary">
              {download ? fill(t("projectFilesDownload"), { size: formatBytes(download.downloadGB * 1e9) }) : t("projectFilesIndex")}
            </p>
            <Button variant="secondary" size="dense" onClick={() => void index(folder)}>
              {t("makeSearchable")}
            </Button>
          </div>
        )
      )}

      {problems.length > 0 && (
        <div role="alert" className="mt-1 text-[0.75rem] leading-4 text-danger">
          {problems.map((problem) => (
            <p key={problem} className="break-words">
              {problem}
            </p>
          ))}
        </div>
      )}

      {removing && (
        <ConfirmDialog
          title={fill(t("removeFolderTitle"), { name: removing })}
          body={t("projectFileRemoveBody")}
          confirmLabel={t("remove")}
          cancelLabel={t("cancel")}
          onCancel={() => setRemoving(null)}
          onConfirm={() => void remove(removing)}
        />
      )}
    </section>
  );
}

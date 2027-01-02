import { useContext, useEffect, useState } from "react";
import { Icon, type IconName } from "../ui";
import { uiText } from "../i18n";
import { kindOf, type FileKind } from "../fileList";
import { swallowed } from "../logger";
import type { CommandFile } from "../types";
import { filesToShow } from "./filesToShow";
import { ImageViewer } from "./ImageViewer";
import { OpenOutsideContext, shownName } from "./openFileContext";
import type { MadeThingsProps } from "./MadeThings";

/** The files that appeared while a reply's commands ran. Nothing here says which command made one. */

const ICONS: Record<FileKind, IconName> = {
  code: "file-code",
  image: "file-image",
  sheet: "table",
  slides: "presentation",
  document: "file-text",
  other: "file",
};
const MOVING = /\.(mp4|webm|mov)$/i;
const SOUND = /\.(mp3|wav|ogg|m4a|flac|aac)$/i;
/** SVG is only named: it can hold a script and addresses of its own. */
const DRAWN = /\.(png|jpe?g|webp|gif)$/i;

const iconOf = (path: string): IconName =>
  MOVING.test(path) ? "film-strip" : SOUND.test(path) ? "waveform" : ICONS[kindOf(path.split(".").pop() ?? "")];

function FileLine({ path, icon, label, note, onOpen }: { path: string; icon: IconName; label: string; note?: string; onOpen?: () => void }) {
  return (
    <div role="listitem" className="flex h-7 items-center gap-2 text-[0.8125rem] leading-none">
      <Icon name={icon} size={16} className="flex-none text-text-tertiary" />
      <span className="min-w-0 truncate leading-5 text-text-primary" title={path}>
        {label}
      </span>
      {note && <span className="flex-none text-text-tertiary">{note}</span>}
      {onOpen && (
        <button
          type="button"
          onClick={onOpen}
          aria-label={`${uiText("openFile")}: ${label}`}
          className="flex-none rounded-sm text-text-secondary underline decoration-rule-strong underline-offset-2 outline-none hover:text-text-primary focus-visible:ring-2 focus-visible:ring-focus"
        >
          {uiText("openFile")}
        </button>
      )}
    </div>
  );
}

function FilePicture({ file, onOpen }: { file: CommandFile; onOpen: () => void }) {
  const [src, setSrc] = useState<string | null | undefined>(undefined);
  const [origin, setOrigin] = useState<HTMLElement | null>(null);
  const { path, workspaceId } = file;
  useEffect(() => {
    let live = true;
    window.draggy?.files
      .read(workspaceId, path)
      .then((result) => live && setSrc((result?.success && result.dataUrl) || null))
      .catch((error: unknown) => {
        swallowed("chat", "the main process already logged this call")(error);
        if (live) setSrc(null);
      });
    return () => {
      live = false;
    };
  }, [path, workspaceId]);
  const name = shownName(path);
  if (src === null) return <FileLine path={path} icon="file-image" label={name} note={uiText("fileGone")} />;
  return (
    <>
      {src && (
        <div role="listitem">
          <button type="button" className="img-inline" aria-label={`${uiText("imageEnlarge")}: ${name}`} onClick={(event) => setOrigin(event.currentTarget)}>
            <img src={src} alt={name} onError={() => setSrc(null)} />
          </button>
        </div>
      )}
      <FileLine path={path} icon="file-image" label={name} onOpen={onOpen} />
      {src && origin && <ImageViewer image={{ src, title: name, path }} origin={origin} onClose={() => setOrigin(null)} t={uiText} />}
    </>
  );
}

export function CommandFiles({ steps }: MadeThingsProps) {
  const openOutside = useContext(OpenOutsideContext);
  const shown = filesToShow(steps);
  if (!shown) return null;
  // Not a heading and a list: the answer's own text styles would make them look like part of what the model wrote.
  return (
    <section aria-label={uiText("filesBelow")} className="mt-3">
      <div className="mb-1 text-[0.75rem] font-medium text-text-tertiary">{uiText("filesBelow")}</div>
      <div role="list" className="flex flex-col">
        {"folder" in shown ? (
          <FileLine
            path={shown.folder}
            icon="folder-simple"
            label={uiText("filesInFolder").replace("{count}", shown.count).replace("{folder}", () => `${shownName(shown.folder)}/`)}
            onOpen={() => openOutside(shown.folder, shown.workspaceId)}
          />
        ) : (
          shown.files.map((file) => {
            const open = () => openOutside(file.path, file.workspaceId);
            return DRAWN.test(file.path) ? (
              <FilePicture key={file.path} file={file} onOpen={open} />
            ) : (
              <FileLine key={file.path} path={file.path} icon={iconOf(file.path)} label={shownName(file.path)} onOpen={open} />
            );
          })
        )}
      </div>
    </section>
  );
}

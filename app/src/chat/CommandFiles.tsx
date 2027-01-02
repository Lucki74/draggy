import { useContext, type MouseEvent } from "react";
import { Icon, type IconName } from "../ui";
import { uiText } from "../i18n";
import { kindOf, type FileKind } from "../fileList";
import type { CommandFile } from "../types";
import { filesToShow } from "./filesToShow";
import { mediaKindOf, type MediaItem, type MediaKind } from "../media/mediaItem";
import { useMediaSource } from "../media/mediaSource";
import { useMedia } from "../media/openMedia";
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
/** SVG is only named: it can hold a script and addresses of its own. */
const DRAWN = /\.(png|jpe?g|webp|gif)$/i;

const PLAYED: Partial<Record<MediaKind, IconName>> = { video: "film-strip", audio: "waveform" };

const iconOf = (path: string): IconName => PLAYED[mediaKindOf(path) ?? "image"] ?? ICONS[kindOf(path.split(".").pop() ?? "")];

function FileLine({ path, icon, label, note, onOpen }: { path: string; icon: IconName; label: string; note?: string; onOpen?: (event: MouseEvent<HTMLElement>) => void }) {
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

const itemOf = ({ path, workspaceId }: CommandFile, kind: MediaKind): MediaItem => ({
  kind,
  name: shownName(path),
  source: { from: "project", workspaceId, path },
});

function FilePicture({ file, onOpen }: { file: CommandFile; onOpen: () => void }) {
  const { open } = useMedia();
  const item = itemOf(file, "image");
  const { src, failed, onError } = useMediaSource(item);
  const { name } = item;
  if (failed) return <FileLine path={file.path} icon="file-image" label={name} note={uiText("fileGone")} />;
  return (
    <>
      {src && (
        <div role="listitem">
          <button type="button" className="img-inline" aria-label={`${uiText("imageEnlarge")}: ${name}`} onClick={(event) => open(item, event.currentTarget)}>
            <img src={src} alt={name} onError={onError} />
          </button>
        </div>
      )}
      <FileLine path={file.path} icon="file-image" label={name} onOpen={onOpen} />
    </>
  );
}

export function CommandFiles({ steps }: MadeThingsProps) {
  const openOutside = useContext(OpenOutsideContext);
  const media = useMedia();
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
            if (DRAWN.test(file.path)) return <FilePicture key={file.path} file={file} onOpen={open} />;
            const kind = mediaKindOf(file.path);
            return (
              <FileLine
                key={file.path}
                path={file.path}
                icon={iconOf(file.path)}
                label={shownName(file.path)}
                onOpen={kind ? (event) => media.open(itemOf(file, kind), event.currentTarget) : open}
              />
            );
          })
        )}
      </div>
    </section>
  );
}

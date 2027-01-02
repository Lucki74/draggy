import { useContext, type AnchorHTMLAttributes, type KeyboardEvent } from "react";
import { Icon } from "../ui";
import { uiFill, uiText } from "../i18n";
import { localMediaPath, mediaAddress, type MediaItem } from "../media/mediaItem";
import { MediaViewerContext, useMedia } from "../media/openMedia";

/** Links and buttons in a chat that open a picture, a video or a sound in the viewer. */

/** A link in an answer. One to a media file is a button, since following it would replace the app's own page. */
export function AnswerLink({ node: _node, href, children, ...rest }: AnchorHTMLAttributes<HTMLAnchorElement> & { node?: unknown }) {
  const { openPath } = useMedia();
  const { workspaceId } = useContext(MediaViewerContext);
  const path = localMediaPath(href ?? "");
  // In a project an SVG is source as well, and the file pane shows it both ways.
  const isSource = path !== null && /\.svg$/i.test(path) && !workspaceId.startsWith("chat:");
  if (!path || isSource) {
    return (
      <a href={href} {...rest}>
        {children}
      </a>
    );
  }
  const press = (event: KeyboardEvent<HTMLElement>) => {
    if (event.key !== "Enter" && event.key !== " ") return;
    event.preventDefault();
    void openPath(path, event.currentTarget);
  };
  // A button element would stand in the line as one block and break the text around it.
  return (
    <span role="button" tabIndex={0} className="media-link" title={rest.title} onClick={(event) => void openPath(path, event.currentTarget)} onKeyDown={press}>
      {children}
    </span>
  );
}

/** A video or a sound by its name, where there is no picture of it to show. */
export function MediaChip({ item }: { item: MediaItem }) {
  const { open } = useMedia();
  return (
    <button
      type="button"
      onClick={(event) => open(item, event.currentTarget)}
      aria-label={uiFill("videoPlay", { name: item.name })}
      className="my-1 inline-flex h-8 max-w-full items-center gap-2 rounded-pill border border-rule bg-surface-base px-3 text-[0.8125rem] text-text-primary hover:border-rule-strong focus-visible:outline-2 focus-visible:outline-offset-2"
    >
      <Icon name="play" size={14} filled className="flex-none text-text-secondary" />
      <span className="truncate">{item.name}</span>
    </button>
  );
}

/** A sent or returned picture as a square that opens it. */
export function AttachedPicture({ item, className }: { item: MediaItem; className: string }) {
  const { open } = useMedia();
  return (
    <button
      type="button"
      onClick={(event) => open(item, event.currentTarget)}
      title={item.name}
      aria-label={`${uiText("imageEnlarge")}: ${item.name}`}
      className="cursor-zoom-in overflow-hidden rounded-sm border border-rule hover:border-rule-strong focus-visible:outline-2 focus-visible:outline-offset-2"
    >
      <img src={mediaAddress(item) ?? undefined} alt={item.name} className={`block object-cover ${className}`} />
    </button>
  );
}

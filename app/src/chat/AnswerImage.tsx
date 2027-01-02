/* Shared token rewrite and context, not a hot-reloaded component module. */
/* eslint-disable react-refresh/only-export-components */
import { createContext, useContext, useEffect, useState } from "react";
import { uiFill, uiText } from "../i18n";
import { hostnameOf } from "../utils";
import type { TrackedImage } from "../images/imageTracker";
import { isVector, localMediaPath, mediaAddress, mediaKindOf, trackedItem, type MediaItem, type MediaKind } from "../media/mediaItem";
import { useMediaSource } from "../media/mediaSource";
import { keepPlaced, useMedia } from "../media/openMedia";
import { SoundCard } from "./SoundAttachment";
import { PlayBadge } from "./VideoAttachment";
import { codeRanges } from "./streamReveal";
import { Icon } from "../ui";

/** A picture the answer placed with {image}img_2|Title{image}, or {image}https://…|Title{image} for one from the web. */

export const ChatImagesContext = createContext<TrackedImage[]>([]);

const TOKEN = /\{image\}([^{}|\n]+?)(?:\|([^{}\n]+?))?\{image\}/g;
// An image token still being written: hidden until it closes, so the raw braces never flash up.
const OPEN_TAIL = /\{image\}[^\n]*$/;
const MIXED = /!\[[^\]\n]*\]\(<?(https?:\/\/[^\s<>)]+)>?\)\|([^|\n{}]+)$/gm;

const escapeTitle = (title: string) => title.replace(/["\\]/g, "\\$&").replace(/[[\]]/g, "\\$&");

/** Rewrites what the pattern finds, except in code. The text is parsed only when there is something to rewrite. */
export function replaceInProse(text: string, pattern: RegExp, streaming: boolean, rewrite: (...groups: string[]) => string): string {
  if (text.search(pattern) < 0) return text;
  const code = codeRanges(text, streaming);
  return text.replace(pattern, (found: string, ...rest: (string | number)[]) => {
    const offset = rest.find((value) => typeof value === "number") as number;
    return code.some(({ start, end }) => offset >= start && offset < end) ? found : rewrite(found, ...(rest as string[]));
  });
}

/** Turns each token into a markdown image of its own block, which the img component then draws. */
export function withImageTokens(text: string, streaming = false): string {
  // A model that mixes the two forms writes ![](url)|Title: the words after the bar are the picture's title.
  const mixed = replaceInProse(text, MIXED, streaming, (_, src, title) => {
    const name = escapeTitle(title.trim());
    return `![${name}](<${src}> "${name}")`;
  });
  if (!mixed.includes("{image}")) return mixed;
  const placed = replaceInProse(mixed, TOKEN, streaming, (_, src, title?: string) => {
    const name = escapeTitle((title ?? "").trim());
    return `\n\n![${name}](<${src.trim()}>${name ? ` "${name}"` : ""})\n\n`;
  });
  return streaming ? replaceInProse(placed, OPEN_TAIL, streaming, () => "") : placed;
}

const CHAT_PICTURE = /!\[((?:\\.|[^\]\\\n])*)\]\(<?(?:(img_\d+)|created\/([^\\/\n<>]+?))>?(?:\s+"(?:\\.|[^"\\\n])*")?\)/gi;

/** The text for a file that leaves the app, where a picture's ID means nothing: its title and file name stand there
 * instead, never its folder. As in the app, an ID the chat does not have leaves nothing. */
export function withPicturesNamed(text: string, images: () => TrackedImage[]): string {
  return replaceInProse(withImageTokens(text), CHAT_PICTURE, false, (_, title, id?: string, created?: string) => {
    const image = id && images().find((one) => one.id === id.toLowerCase());
    const file = created ?? (image ? (image.path?.split(/[\\/]/).pop() ?? image.label) : "");
    if (!file) return "";
    return `*Picture: ${title ? `${title} (${file})` : file}*`;
  });
}

const WEB = /^https?:\/\//i;
// Public image hosts that fetch nothing else and whose access logs a page author cannot read.
// Not images.unsplash.com: its mark= and blend= fetch any address.
const TRUSTED_IMAGE_HOSTS: ReadonlySet<string> = new Set([
  "upload.wikimedia.org",
  "commons.wikimedia.org",
  "images.pexels.com",
  "cdn.pixabay.com",
  "live.staticflickr.com",
]);

/** An https address on a trusted host itself, with no port or login: a suffix such as upload.wikimedia.org.evil.com is not one. */
function isTrustedImageHost(src: string): boolean {
  try {
    const url = new URL(src);
    return url.protocol === "https:" && !url.username && !url.password && !url.port && TRUSTED_IMAGE_HOSTS.has(url.hostname);
  } catch {
    return false;
  }
}

/** The kind a web address names by its path, or null. A model can also write one that is no address at all. */
function webKindOf(src: string): MediaKind | null {
  try {
    return mediaKindOf(new URL(src).pathname);
  } catch {
    return null;
  }
}

// A picture a cloud account drew and saved to the created files: {image}created/<file>{image}.
const CREATED = /^created\/([^\\/]+)$/;

/** A picture in the answer, at its own proportions. One that will not load says so. */
function PlacedImage({ item, title }: { item: MediaItem; title?: string }) {
  const { open } = useMedia();
  const { src, failed, onError } = useMediaSource(item);
  const { source, name } = item;
  if (failed)
    return (
      <span className="img-missing" role="note">
        <Icon name="image" size={14} />
        <span>{uiText(source.from === "web" ? "imageWebUnavailable" : "imageUnavailable")}</span>
        <span className="text-text-tertiary">{source.from === "web" ? hostnameOf(source.url) : name}</span>
      </span>
    );
  if (!src) return null;
  return (
    <button type="button" className={isVector(item) ? "img-inline drawing" : "img-inline"} aria-label={`${uiText("imageEnlarge")}: ${name}`} onClick={(event) => open(item, event.currentTarget)}>
      <img src={src} alt={name} referrerPolicy="no-referrer" onError={onError} />
      {title && <span className="htitle">{title}</span>}
    </button>
  );
}

/** A video on disk: its first frame, which opens it. Where the page's player cannot read the file, as on Linux, its name stands there. */
function PlacedVideo({ item }: { item: MediaItem }) {
  const { open } = useMedia();
  const [noFrame, setNoFrame] = useState(false);
  const address = mediaAddress(item);
  return (
    <button type="button" className="img-inline video" aria-label={uiFill("videoPlay", { name: item.name })} onClick={(event) => open(item, event.currentTarget)}>
      {address && !noFrame ? (
        // WebKit draws no frame before it is asked for a moment.
        <video src={`${address}#t=0.1`} preload="metadata" muted playsInline onError={() => setNoFrame(true)} />
      ) : (
        <span className="name">{item.name}</span>
      )}
      <PlayBadge className="w-10 h-10" icon={20} />
    </button>
  );
}

/** A media file an answer places by its path, looked up when it is drawn. */
function LinkedMedia({ path, title }: { path: string; title?: string }) {
  const { find } = useMedia();
  const [found, setFound] = useState<Awaited<ReturnType<typeof find>> | null>(null);
  useEffect(() => {
    let live = true;
    void find(path).then((answer) => live && setFound(answer));
    return () => {
      live = false;
    };
  }, [find, path]);
  if (!found) return null;
  if ("problem" in found)
    return (
      <span className="img-missing" role="note">
        <Icon name="file" size={14} className="shrink-0" />
        <span>{found.problem}</span>
      </span>
    );
  const { item } = found;
  return (
    <span data-placed className={item.kind === "audio" ? "block mt-3 mb-4" : "contents"} ref={(element) => keepPlaced(element, item)}>
      {item.kind === "video" ? <PlacedVideo item={item} /> : item.kind === "audio" ? <SoundCard item={item} t={uiText} /> : <PlacedImage item={item} title={title} />}
    </span>
  );
}

/** What an answer places with `![](address)` or a media tag, whose kind comes along. */
export function AnswerImage({ src, title, "data-kind": tag }: { src?: string; alt?: string; title?: string; "data-kind"?: MediaKind }) {
  const images = useContext(ChatImagesContext);
  // Other web pictures load only on a click: an answer steered by a page could otherwise send data out in the address.
  const [clicked, setClicked] = useState<string | null>(null);
  const wanted = String(src ?? "").trim();
  if (WEB.test(wanted)) {
    const host = hostnameOf(wanted);
    const kind = tag ?? webKindOf(wanted);
    // The page may play nothing from the web, so the browser does.
    if (kind === "video" || kind === "audio")
      return (
        <a className="img-missing" href={wanted}>
          <Icon name={kind === "video" ? "film-strip" : "waveform"} size={14} />
          <span>{uiText(kind === "video" ? "videoWebOpen" : "soundWebOpen")}</span>
          <span className="text-text-tertiary">{host}</span>
        </a>
      );
    if (clicked === wanted || isTrustedImageHost(wanted))
      return <PlacedImage key={wanted} item={{ kind: "image", name: title || host, source: { from: "web", url: wanted } }} title={title} />;
    return (
      <button type="button" className="img-missing" onClick={() => setClicked(wanted)}>
        <Icon name="image" size={14} />
        <span>{uiText("imageWebLoad")}</span>
        <span className="text-text-tertiary">{host}</span>
      </button>
    );
  }
  const created = CREATED.exec(wanted)?.[1];
  if (created && (mediaKindOf(created) ?? "image") === "image") return <PlacedImage item={{ kind: "image", name: title || created, source: { from: "created", file: created } }} title={title} />;
  const tracked = images.find((image) => image.id === wanted.toLowerCase());
  const item = tracked && trackedItem(tracked);
  if (item) return <PlacedImage item={title ? { ...item, name: title } : item} title={title} />;
  const path = created ?? localMediaPath(wanted);
  // An ID the chat does not have draws nothing rather than a broken icon.
  return path ? <LinkedMedia key={path} path={path} title={title} /> : null;
}

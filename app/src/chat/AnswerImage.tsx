/* Shared token rewrite and context, not a hot-reloaded component module. */
/* eslint-disable react-refresh/only-export-components */
import { createContext, useContext, useEffect, useState } from "react";
import { draggyUrl } from "../appUrl";
import { uiText } from "../i18n";
import { hostnameOf } from "../utils";
import { swallowed } from "../logger";
import type { TrackedImage } from "../images/imageTracker";
import { ImageViewer } from "./ImageViewer";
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
// A picture a cloud account drew and saved to the created files: {image}created/<file>{image}.
const CREATED = /^created\/([^\\/]+)$/;

/** Where a tracked picture can be read from; a project picture needs the file tools, so it comes back later. */
function useTrackedSrc(image: TrackedImage | undefined): string | null {
  const [projectSrc, setProjectSrc] = useState<string | null>(null);
  const project = image?.origin === "generated" && image.location === "project" ? image : undefined;
  useEffect(() => {
    if (!project?.path) return;
    let cancelled = false;
    window.draggy?.files
      .read(project.workspaceId || "default", project.path)
      .then((result) => {
        if (!cancelled && result?.success && result.dataUrl) setProjectSrc(result.dataUrl);
      })
      .catch(swallowed("chat", "the main process already logged this call"));
    return () => {
      cancelled = true;
    };
  }, [project?.path, project?.workspaceId]);
  if (!image) return null;
  if (image.dataUrl) return image.dataUrl;
  if (project) return projectSrc;
  const file = image.path?.split(/[\\/]/).pop();
  return file ? draggyUrl(`images/${encodeURIComponent(file)}`) : null;
}

export function AnswerImage({ src, title }: { src?: string; alt?: string; title?: string }) {
  const images = useContext(ChatImagesContext);
  const [origin, setOrigin] = useState<HTMLElement | null>(null);
  const [broken, setBroken] = useState(false);
  // Other web pictures load only on a click: an answer steered by a page could otherwise send data out in the address.
  const [clicked, setClicked] = useState<string | null>(null);
  const wanted = String(src ?? "").trim();
  const allowed = clicked === wanted || isTrustedImageHost(wanted);
  const web = WEB.test(wanted);
  const created = CREATED.exec(wanted)?.[1];
  const tracked = web || created ? undefined : images.find((image) => image.id === wanted.toLowerCase());
  const trackedSrc = useTrackedSrc(tracked);
  const shown = web ? wanted : created ? draggyUrl(`images/${encodeURIComponent(created)}`) : trackedSrc;
  // A web picture that will not load says so, so the answer never points at nothing.
  if (web && broken)
    return (
      <span className="img-missing" role="note">
        <Icon name="image" size={14} />
        <span>{uiText("imageWebUnavailable")}</span>
        <span className="text-text-tertiary">{hostnameOf(wanted)}</span>
      </span>
    );
  if (web && !allowed)
    return (
      <button type="button" className="img-missing" onClick={() => setClicked(wanted)}>
        <Icon name="image" size={14} />
        <span>{uiText("imageWebLoad")}</span>
        <span className="text-text-tertiary">{hostnameOf(wanted)}</span>
      </button>
    );
  // An ID the chat does not have draws nothing rather than a broken icon.
  if (!shown || broken) return null;
  const name = title || tracked?.label || (web ? hostnameOf(wanted) : wanted);

  return (
    <>
      <button type="button" className="img-inline" aria-label={`${uiText("imageEnlarge")}: ${name}`} onClick={(event) => setOrigin(event.currentTarget)}>
        <img src={shown} alt={name} referrerPolicy="no-referrer" onError={() => setBroken(true)} />
        {title && <span className="htitle">{title}</span>}
      </button>
      {origin && (
        <ImageViewer
          image={{ src: shown, title: name, host: web ? hostnameOf(wanted) : undefined, path: tracked?.path, recipe: tracked?.origin === "generated" ? { prompt: tracked.label, seed: tracked.seed, width: tracked.width, height: tracked.height } : undefined }}
          origin={origin}
          onClose={() => setOrigin(null)}
          t={uiText}
        />
      )}
    </>
  );
}

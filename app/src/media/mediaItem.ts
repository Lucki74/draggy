import { draggyUrl } from "../appUrl";
import { looksLikeImage } from "../chat/attachments";
import { soundRefOf } from "../chat/soundRef";
import { videoRefOf } from "../chat/videoRef";
import type { ImageRecipe } from "../chat/ImageBatchDialog";
import type { TrackedImage } from "../images/imageTracker";
import type { Attachment, ImageStepInfo, Message, SoundRef, VideoRef } from "../types";
import type { Size } from "../ui/imageView";

/** One picture, video or sound, whoever sent or made it, and where its bytes are. */

export type MediaKind = "image" | "video" | "audio";

export type MediaSource =
  | { from: "inline"; dataUrl: string }
  | { from: "stored"; hash: string }
  /** `address` is there when the app was already asked for the file, as `window.draggy.media.open` gives it. */
  | { from: "created"; file: string; path?: string; address?: string }
  | { from: "project"; workspaceId: string; path: string; address?: string }
  /** Only for an address the user asked to load. */
  | { from: "web"; url: string };

export interface MediaItem {
  kind: MediaKind;
  name: string;
  source: MediaSource;
  size?: Size;
  /** Where a video starts, in seconds. */
  startAt?: number;
  /** What a picture was drawn from here, to compare variations of it. */
  recipe?: ImageRecipe;
}

const KINDS: Record<MediaKind, readonly string[]> = {
  image: ["png", "jpg", "jpeg", "jfif", "gif", "webp", "svg", "bmp", "avif", "apng", "ico"],
  video: ["mp4", "webm", "mov"],
  audio: ["mp3", "wav", "ogg", "m4a", "flac", "aac"],
};

export const fileNameOf = (path: string): string => path.split(/[\\/]/).pop() ?? "";

/** What the viewer would show a file as, by its extension. Null for a file that is not media. */
export function mediaKindOf(path: string): MediaKind | null {
  const extension = /[^.]\.([^.]+)$/.exec(fileNameOf(path))?.[1].toLowerCase();
  if (!extension) return null;
  return (Object.keys(KINDS) as MediaKind[]).find((kind) => KINDS[kind].includes(extension)) ?? null;
}

// A scheme or two slashes make it a web address, which goes to the browser like any other link.
const WEB_OR_ANCHOR = /^([a-z][a-z\d+.-]*:|\/\/|#)/i;

/** The local media file an address in an answer names, or null for any other address. */
export function localMediaPath(address: string): string | null {
  const path = address.trim().replace(/[?#].*$/, "");
  return !WEB_OR_ANCHOR.test(path) && mediaKindOf(path) ? path : null;
}

/** Names what an item shows, so the same picture met in two places of a chat counts once. */
export function mediaKey({ source }: MediaItem): string {
  switch (source.from) {
    case "inline":
      return source.dataUrl;
    case "stored":
      return `stored:${source.hash}`;
    case "created":
      return `created:${source.file}`;
    case "project":
      return `project:${source.workspaceId}:${source.path}`;
    case "web":
      return source.url;
  }
}

// The draggy://images/ protocol serves exactly these types from the created files.
const SERVED_CREATED = /\.(png|jpe?g|webp)$/i;

/** Whether a picture is drawn from shapes, which stay sharp at any size. */
export function isVector({ source }: MediaItem): boolean {
  switch (source.from) {
    case "inline":
      return source.dataUrl.startsWith("data:image/svg");
    case "stored":
      return false;
    case "created":
      return /\.svg$/i.test(source.file);
    case "project":
      return /\.svg$/i.test(source.path);
    case "web":
      return /\.svg$/i.test(source.url);
  }
}

/** The address an item loads from, or null when the app has to be asked for one first. */
export function mediaAddress({ source }: MediaItem): string | null {
  switch (source.from) {
    case "inline":
      return source.dataUrl;
    case "stored":
      return draggyUrl(`video/${source.hash}`);
    case "created":
      if (SERVED_CREATED.test(source.file)) return draggyUrl(`images/${encodeURIComponent(source.file)}`);
      return source.address ? draggyUrl(source.address) : null;
    case "project":
      return source.address ? draggyUrl(source.address) : null;
    case "web":
      return source.url;
  }
}

export const videoItem = (video: VideoRef): MediaItem => ({
  kind: "video",
  name: video.name,
  source: { from: "stored", hash: video.hash },
  size: video.meta ? { width: video.meta.width, height: video.meta.height } : undefined,
});

export const soundItem = (sound: SoundRef): MediaItem => ({ kind: "audio", name: sound.name, source: { from: "stored", hash: sound.hash } });

/** The picture, video or sound in an attachment, or null for any other file and for a picture whose bytes are gone. */
export function attachmentItem(file: Attachment): MediaItem | null {
  const video = videoRefOf(file);
  if (video) return videoItem(video);
  const sound = soundRefOf(file);
  if (sound) return soundItem(sound);
  const { name, type, content } = file;
  if (!content) return null;
  const isPicture = type.startsWith("image/") || (content.startsWith("data:image") && looksLikeImage({ name, type, size: 0 }));
  if (!isPicture) return null;
  const dataUrl = content.startsWith("data:") ? content : `data:${type};base64,${content}`;
  return { kind: "image", name, source: { from: "inline", dataUrl } };
}

/** A picture the image engine finished, or null while there is none. */
export function generatedItem(info: ImageStepInfo): MediaItem | null {
  if (info.status !== "done") return null;
  const name = info.title || info.imageId || info.prompt;
  const size = info.width && info.height ? { width: info.width, height: info.height } : undefined;
  const recipe = { prompt: info.prompt, seed: info.seed, width: info.width, height: info.height };
  if (info.location === "project" && info.path) {
    return { kind: "image", name, size, recipe, source: { from: "project", workspaceId: info.workspaceId || "default", path: info.path } };
  }
  if (info.location === "created" && info.filename) {
    return { kind: "image", name, size, recipe, source: { from: "created", file: info.filename, path: info.path } };
  }
  return null;
}

/** A picture the chat numbered, as an answer names it. */
export function trackedItem(image: TrackedImage): MediaItem | null {
  if (image.dataUrl) return { kind: "image", name: image.label, source: { from: "inline", dataUrl: image.dataUrl } };
  if (!image.path) return null;
  const source: MediaSource =
    image.location === "project"
      ? { from: "project", workspaceId: image.workspaceId || "default", path: image.path }
      : { from: "created", file: fileNameOf(image.path), path: image.path };
  const { label: prompt, seed, width, height } = image;
  const recipe = image.origin === "generated" ? { prompt, seed, width, height } : undefined;
  return { kind: "image", name: prompt, source, recipe };
}

/** What the viewer steps through in a chat, in the order it was sent and made. */
export function chatMedia(messages: Message[]): MediaItem[] {
  return messages.flatMap((message) => [
    ...(message.attachments ?? []).map(attachmentItem),
    ...(message.steps ?? []).map((step) => (step.type === "image" && step.image ? generatedItem(step.image) : null)),
  ]).filter((item) => item !== null);
}

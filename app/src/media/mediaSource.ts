import { useEffect, useRef, useState, type SyntheticEvent } from "react";
import { loggedFetch, logRendererEvent, logSwallow } from "../logger";
import { draggyUrl } from "../appUrl";
import { mediaAddress, mediaKey, type MediaItem } from "./mediaItem";

/** WebKitGTK refuses an address over 64MB, and base64 makes a third more. */
const MAX_DATA_BYTES = 48_000_000;
/** Above this a video plays only from draggy://. A phone records about a minute and a half in it. */
const MAX_COPIED_BYTES = 200 * 1024 * 1024;

/** Newer than the library TypeScript checks against. */
type Emptied = ArrayBuffer & { transfer?: (size: number) => ArrayBuffer };

/** A blob: must load its start and then play. One that plays while it loads can break off with an error on WebKitGTK. */
export const startsOnceLoaded = (src: string | null) => src?.startsWith("blob:") ?? false;

/**
 * A video or a sound as an address of its own, read in the ranges the draggy:// host serves; null when it is over the cap
 * or `left` says it is no longer on screen. data: where it fits, which WebKitGTK plays best.
 */
async function copyInRanges(url: string, cap: number, left: AbortSignal): Promise<string | null> {
  const parts: ArrayBuffer[] = [];
  let read = 0;
  let size = Infinity;
  let type = "";
  while (read < size) {
    if (left.aborted) return null;
    const reply = await loggedFetch(url, { headers: { Range: `bytes=${read}-` } });
    size = Number(reply.headers.get("content-range")?.split("/")[1]);
    if (!reply.ok || !(size <= cap)) return null;
    type = reply.headers.get("content-type") ?? "";
    const part = await reply.arrayBuffer();
    if (part.byteLength === 0) return null;
    parts.push(part);
    read += part.byteLength;
  }
  const copy = new Blob(parts, { type });
  // The pieces would stay beside the copy, as much memory again, until the next clean-up.
  for (const part of parts as Emptied[]) part.transfer?.(0);
  if (size > MAX_DATA_BYTES) return URL.createObjectURL(copy);
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result as string);
    reader.onerror = () => reject(reader.error as DOMException);
    reader.readAsDataURL(copy);
  });
}

/** Asks the app for the address of a file in a project or among the created files. */
async function addressOf({ source }: MediaItem): Promise<string | null> {
  const media = window.draggy?.media;
  if (!media || (source.from !== "project" && source.from !== "created")) return null;
  const file = await (source.from === "project" ? media.open(source.workspaceId, source.path) : media.open(null, source.path ?? source.file));
  return file.success ? draggyUrl(file.address) : null;
}

/** Where an <img>, <video> or <audio> loads an item from. `src` is null while the app is asked for it. */
export function useMediaSource(item: MediaItem | null): { src: string | null; failed: boolean; onError: (event: SyntheticEvent<HTMLElement>) => void } {
  const key = item ? mediaKey(item) : "";
  const address = item ? mediaAddress(item) : null;
  const [found, setFound] = useState<{ key: string; src: string | null }>({ key: "", src: null });
  const settled = found.key === key;
  const src = settled ? found.src : address;
  useEffect(
    () => () => {
      if (found.src && startsOnceLoaded(found.src)) URL.revokeObjectURL(found.src);
    },
    [found.src],
  );

  /** The key on screen, so a read that ends after the item changed or went away is dropped. */
  const wanted = useRef("");
  /** The copy being read, which stops with the item on screen: a long film is not read for nobody. */
  const copying = useRef<AbortController | null>(null);
  useEffect(() => {
    wanted.current = key;
    if (item && !address) {
      addressOf(item)
        .catch((error) => logSwallow("media.read", error, "the file is shown as one that cannot be shown"))
        .then((read) => {
          if (wanted.current === key) setFound({ key, src: read ?? null });
        });
    }
    return () => {
      wanted.current = "";
      copying.current?.abort();
    };
    // The key stands for the item, which callers build anew on each render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, address]);

  const onError = ({ currentTarget }: SyntheticEvent<HTMLElement>) => {
    if (currentTarget instanceof HTMLMediaElement) {
      const { error, src: played } = currentTarget;
      logRendererEvent("media.play", "INFO", "a player gave up", { code: error?.code, reason: error?.message, scheme: played.slice(0, played.indexOf(":")) });
    }
    // WebKitGTK's player reads no app scheme, so when draggy:// fails a copy is tried.
    if (!item || item.kind === "image" || !src?.startsWith(draggyUrl(""))) return setFound({ key, src: null });
    // Only a video the user opened is worth this much memory; a sound is read as soon as its card shows.
    copying.current?.abort();
    const { signal } = (copying.current = new AbortController());
    copyInRanges(src, item.kind === "video" ? MAX_COPIED_BYTES : MAX_DATA_BYTES, signal)
      .catch((error) => logSwallow("media.copy", error, "the file shows its name instead"))
      .then((copy) => {
        if (!signal.aborted) setFound({ key, src: copy ?? null });
        else if (copy && startsOnceLoaded(copy)) URL.revokeObjectURL(copy);
      });
  };
  return { src, failed: settled && !src, onError };
}

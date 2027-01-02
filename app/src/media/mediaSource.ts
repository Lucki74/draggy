import { useEffect, useRef, useState, type SyntheticEvent } from "react";
import { loggedFetch, logRendererEvent, logSwallow } from "../logger";
import { draggyUrl } from "../appUrl";
import { mediaAddress, mediaKey, type MediaItem } from "./mediaItem";

/** Above this a file plays only from draggy://. WebKitGTK refuses an address over 64MB, and base64 makes a third more. */
const MAX_COPIED_BYTES = 48_000_000;

/**
 * A video or a sound as a data: address, read in the ranges the draggy:// host serves; null when it is over the cap.
 * Not blob:, which WebKitGTK plays through a 2MB ring buffer: a longer film comes out garbled or stops.
 */
async function copyInRanges(url: string): Promise<string | null> {
  const parts: ArrayBuffer[] = [];
  let read = 0;
  let size = Infinity;
  let type = "";
  while (read < size) {
    const reply = await loggedFetch(url, { headers: { Range: `bytes=${read}-` } });
    size = Number(reply.headers.get("content-range")?.split("/")[1]);
    if (!reply.ok || !(size <= MAX_COPIED_BYTES)) return null;
    type = reply.headers.get("content-type") ?? "";
    const part = await reply.arrayBuffer();
    if (part.byteLength === 0) return null;
    parts.push(part);
    read += part.byteLength;
  }
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result as string);
    reader.onerror = () => reject(reader.error as DOMException);
    reader.readAsDataURL(new Blob(parts, { type }));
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

  /** The key on screen, so a read that ends after the item changed or went away is dropped. */
  const wanted = useRef("");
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
    copyInRanges(src)
      .catch((error) => logSwallow("media.copy", error, "the file shows its name instead"))
      .then((copy) => {
        if (wanted.current === key) setFound({ key, src: copy ?? null });
      });
  };
  return { src, failed: settled && !src, onError };
}

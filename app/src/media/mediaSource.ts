import { useEffect, useRef, useState } from "react";
import { loggedFetch, logSwallow } from "../logger";
import { mediaAddress, mediaKey, type MediaItem } from "./mediaItem";

/** Above this a video plays only from draggy://: the 200MB the app already takes across IPC for a pasted video. */
const MAX_COPIED_VIDEO_BYTES = 200 * 1024 * 1024;

/** A stored video's bytes, read in the ranges the draggy:// host serves; null when it is over the cap. */
async function readStoredVideo(url: string): Promise<Blob | null> {
  const parts: ArrayBuffer[] = [];
  let read = 0;
  let size = Infinity;
  let type = "";
  while (read < size) {
    const reply = await loggedFetch(url, { headers: { Range: `bytes=${read}-` } });
    size = Number(reply.headers.get("content-range")?.split("/")[1]);
    if (!reply.ok || !(size <= MAX_COPIED_VIDEO_BYTES)) return null;
    type = reply.headers.get("content-type") ?? "";
    const part = await reply.arrayBuffer();
    if (part.byteLength === 0) return null;
    parts.push(part);
    read += part.byteLength;
  }
  return new Blob(parts, { type });
}

/** The bytes of an item no address serves, as an address of their own. */
async function readItem({ source }: MediaItem): Promise<string | null> {
  if (source.from === "project") {
    const file = await window.draggy?.files?.read(source.workspaceId, source.path);
    return (file?.success && file.dataUrl) || null;
  }
  if (source.from === "created" && source.path && /\.svg$/i.test(source.file)) {
    const file = await window.draggy?.readCreatedFile(source.path);
    if (!file?.success || !file.text || file.truncated) return null;
    return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(file.text)}`;
  }
  return null;
}

/** Where an <img>, <video> or <audio> loads an item from. `src` is null while its bytes are read. */
export function useMediaSource(item: MediaItem | null): { src: string | null; failed: boolean; onError: () => void } {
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
      readItem(item)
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

  // A copy is let go when another takes its place.
  const copy = settled && src?.startsWith("blob:") ? src : null;
  useEffect(() => () => void (copy && URL.revokeObjectURL(copy)), [copy]);

  const onError = () => {
    if (item?.source.from !== "stored" || src !== address || !address) return setFound({ key, src: null });
    // WebKitGTK's player reads no app scheme, so when draggy:// fails a blob: copy is tried.
    readStoredVideo(address)
      .catch((error) => logSwallow("video.copy", error, "the video shows its name instead"))
      .then((blob) => {
        if (wanted.current === key) setFound({ key, src: blob ? URL.createObjectURL(blob) : null });
      });
  };
  return { src, failed: settled && !src, onError };
}

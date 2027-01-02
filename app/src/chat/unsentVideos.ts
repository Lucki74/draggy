import { useEffect } from "react";
import type { QueuedMessage } from "../types";
import { swallowed } from "../logger";
import { draftFiles } from "./composerDrafts";
import { soundRefOf } from "./soundRef";
import { videoRefOf } from "./videoRef";

/** Far below the day that storage keeps a video or a sound it finds no use for. */
const KEEP_EVERY_MS = 60 * 60 * 1000;

/** Names the videos and sounds in drafts and queues to storage from time to time. It cannot see them, so a delete would remove them. */
export function useUnsentVideos(queues: Record<string, QueuedMessage[]>): void {
  useEffect(() => {
    const keep = () => {
      const queued = Object.values(queues).flatMap((queue) => queue.flatMap((item) => item.attachments ?? []));
      const hashes = [...new Set([...draftFiles(), ...queued].flatMap((file) => (videoRefOf(file) ?? soundRefOf(file))?.hash ?? []))];
      if (hashes.length > 0) void window.draggy?.video.keep(hashes).catch(swallowed("chat", "the next call names them again"));
    };
    keep();
    const timer = setInterval(keep, KEEP_EVERY_MS);
    return () => clearInterval(timer);
  }, [queues]);
}

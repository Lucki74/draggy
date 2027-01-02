import { useEffect, useState } from "react";
import { logSwallow } from "../logger";

const posters = new Map<string, string>();

/** A small frame of a video, fetched once and kept for the session: by the hash of one kept with the chats, or by the
 * address of one an answer shows. Null while there is none. */
export function usePoster(from: "hash" | "address", video: string): string | null {
  const [, redraw] = useState(0);
  useEffect(() => {
    if (!video || posters.has(video) || !window.draggy?.video) return;
    let live = true;
    window.draggy.video
      .poster(from === "hash" ? { hash: video } : { address: video })
      .then((reply) => {
        if (!reply.success) return;
        posters.set(video, `data:${reply.image.mime};base64,${reply.image.data}`);
        if (live) redraw((count) => count + 1);
      })
      .catch((error) => logSwallow("video.poster", error, "its name or an icon is shown instead"));
    return () => {
      live = false;
    };
  }, [from, video]);
  return posters.get(video) ?? null;
}

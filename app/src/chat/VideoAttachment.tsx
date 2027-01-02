import { useContext, useEffect, useState } from "react";
import { uiFill, uiText } from "../i18n";
import { videoItem } from "../media/mediaItem";
import { ChatMediaContext, useMedia } from "../media/openMedia";
import { Icon, IconButton } from "../ui";
import { MediaTile } from "../ui/ImagePreview";
import { logSwallow } from "../logger";
import type { VideoRef } from "../types";
import { formatDuration, videoFrameKey, videoFrameUrls } from "./videoRef";
import { startVideoIndex, useVideoIndexState } from "./videoStatus";

const posters = new Map<string, string>();

/** A small frame for the chip and the turn, fetched once per video and kept for the session. */
function usePoster(hash: string): string | null {
  const [poster, setPoster] = useState<string | null>(posters.get(hash) ?? null);
  useEffect(() => {
    if (posters.has(hash) || !window.draggy?.video) return;
    let live = true;
    window.draggy.video
      .poster(hash)
      .then((reply) => {
        if (!reply.success) return;
        const url = `data:${reply.image.mime};base64,${reply.image.data}`;
        posters.set(hash, url);
        if (live) setPoster(url);
      })
      .catch((error) => logSwallow("video.poster", error, "the chip shows an icon instead"));
    return () => {
      live = false;
    };
  }, [hash]);
  return poster;
}

function Thumb({ poster, className }: { poster: string | null; className: string }) {
  return poster ? (
    <img src={poster} alt="" className={`${className} object-cover`} />
  ) : (
    <span className={`${className} grid place-items-center bg-surface-tint text-text-secondary`}>
      <Icon name="film-strip" size={16} />
    </span>
  );
}

/** The frames a video step looked at, small and in order. Each opens the video where it was taken. Frames not on hand, such as after a restart, are fetched once more. */
export function VideoStepFrames({ hash, times }: { hash: string; times: number[] }) {
  const [, redraw] = useState(0);
  const { open } = useMedia();
  const chat = useContext(ChatMediaContext);
  useEffect(() => {
    const missing = times.filter((time) => !videoFrameUrls.has(videoFrameKey(hash, time)));
    if (missing.length === 0 || !window.draggy?.video) return;
    let live = true;
    window.draggy.video
      .frames(hash, missing, { maxSide: 160 })
      .then((reply) => {
        if (!reply.success) return;
        missing.forEach((time, i) => {
          const frame = reply.frames?.[i];
          if (frame) videoFrameUrls.set(videoFrameKey(hash, time), `data:${frame.image.mime};base64,${frame.image.data}`);
        });
        if (live) redraw((n) => n + 1);
      })
      .catch((error) => logSwallow("video.stepFrames", error, "the step shows placeholders instead"));
    return () => {
      live = false;
    };
  }, [hash, times]);
  const openAt = (time: number, opener: HTMLElement) => {
    const sent = chat().find(({ source }) => source.from === "stored" && source.hash === hash);
    open({ ...(sent ?? videoItem({ kind: "video", hash, name: uiText("videoAttached"), meta: null })), startAt: time }, opener);
  };
  return (
    <div className="flex flex-wrap gap-1.5">
      {times.map((time) => (
        <button
          key={time}
          type="button"
          onClick={(event) => openAt(time, event.currentTarget)}
          aria-label={uiFill("videoPlay", { name: formatDuration(time) })}
          className="flex cursor-pointer flex-col items-center gap-0.5 rounded focus-visible:outline-2 focus-visible:outline-offset-2"
        >
          <Thumb poster={videoFrameUrls.get(videoFrameKey(hash, time)) ?? null} className="h-12 w-20 rounded" />
          <span className="font-mono text-[0.6875rem] text-text-tertiary">{formatDuration(time)}</span>
        </button>
      ))}
    </div>
  );
}

export const PlayBadge = ({ className, icon }: { className: string; icon: number }) => (
  <span className="absolute inset-0 grid place-items-center">
    <span className={`grid place-items-center rounded-full bg-black/60 text-white ${className}`}>
      <Icon name="play" size={icon} />
    </span>
  </span>
);

/** Composer tile, the size of an image's: the poster, which opens the video large. */
export function VideoTile({ video, onDelete, t }: { video: VideoRef; onDelete: () => void; t: (key: string) => string }) {
  const poster = usePoster(video.hash);
  const { open } = useMedia();
  const state = useVideoIndexState(video.hash);
  return (
    <MediaTile onDelete={onDelete}>
      {(className) => (
        <span data-testid="video-tile" className={`${className} relative block overflow-hidden`}>
          <button
            type="button"
            onClick={(event) => open(videoItem(video), event.currentTarget)}
            aria-label={t("videoPlay").replace("{name}", () => video.name)}
            title={video.name}
            className="absolute inset-0 cursor-pointer focus-visible:outline-2 focus-visible:-outline-offset-2"
          >
            <Thumb poster={poster} className="h-full w-full" />
            <PlayBadge className="w-8 h-8" icon={16} />
          </button>
          {state?.status === "running" && (
            <span role="status" className="pointer-events-none absolute bottom-1 start-1 px-1 rounded-xs bg-black/60 text-[0.625rem] text-white tabular-nums">
              {t("videoIndexing").replace("{percent}", String(Math.round(state.progress * 100)))}
            </span>
          )}
          {state?.status === "failed" && (
            <span className="absolute bottom-0.5 start-0.5 rounded-full bg-surface-base">
              <IconButton
                size="sm"
                label={t("videoRetryIndex")}
                title={`${t("videoIndexFailed")}: ${state.error}`}
                name="arrow-clockwise"
                onClick={() => void startVideoIndex(video.hash)}
              />
            </span>
          )}
        </span>
      )}
    </MediaTile>
  );
}

/** A sent video: its poster, which opens it. */
export function VideoTurnCard({ video, t }: { video: VideoRef; t: (key: string) => string }) {
  const poster = usePoster(video.hash);
  const { open } = useMedia();
  return (
    <button
      type="button"
      onClick={(event) => open(videoItem(video), event.currentTarget)}
      aria-label={t("videoPlay").replace("{name}", () => video.name)}
      title={video.name}
      className="relative block w-[240px] h-[135px] rounded-sm overflow-hidden border border-rule hover:border-rule-strong focus-visible:outline-2 focus-visible:outline-offset-2 cursor-pointer"
    >
      <Thumb poster={poster} className="w-full h-full" />
      <PlayBadge className="w-10 h-10" icon={20} />
    </button>
  );
}

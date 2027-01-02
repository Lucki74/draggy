import { useContext, useEffect, useRef, useState } from "react";
import { uiFill, uiText } from "../i18n";
import { videoItem } from "../media/mediaItem";
import { useMediaSource } from "../media/mediaSource";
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

/** Composer tile, the size of an image's: the poster with a play button that plays the video muted in place.
 * A video the webview cannot decode, such as WebKitGTK without its codecs, shows its name and an icon instead. */
export function VideoTile({
  video,
  onDelete,
  t,
}: {
  video: VideoRef;
  onDelete: () => void;
  t: (key: string) => string;
}) {
  const poster = usePoster(video.hash);
  const state = useVideoIndexState(video.hash);
  const player = useRef<HTMLVideoElement>(null);
  const [playing, setPlaying] = useState(false);
  const source = useMediaSource(videoItem(video));
  const percent = state?.status === "running" ? Math.round(state.progress * 100) : null;
  const failed = state?.status === "failed";
  const toggle = () => {
    const element = player.current;
    if (!element) return;
    if (!element.paused) element.pause();
    else element.play().catch((error) => logSwallow("video.tilePlay", error, "the tile stays paused"));
  };
  return (
    <MediaTile onDelete={onDelete}>
      {(className) =>
        source.failed ? (
          <span
            role="img"
            aria-label={`${t("videoAttached")}: ${video.name}`}
            title={video.name}
            data-testid="video-tile"
            className={`${className} flex flex-col items-center justify-center gap-1 p-1.5 bg-surface-tint text-text-secondary`}
          >
            <Icon name="film-strip" size={20} />
            <span className="w-full truncate text-center text-[0.6875rem]">{video.name}</span>
          </span>
        ) : (
          <span title={video.name} data-testid="video-tile" className={`${className} relative block overflow-hidden bg-surface-tint`}>
            <video
              ref={player}
              src={source.src ?? undefined}
              poster={poster ?? undefined}
              muted
              playsInline
              preload="metadata"
              onPlay={() => setPlaying(true)}
              onPause={() => setPlaying(false)}
              onError={source.onError}
              className="block w-full h-full object-cover"
            />
            {!poster && !playing && (
              <span className="absolute inset-0 grid place-items-center text-text-secondary">
                <Icon name="film-strip" size={20} />
              </span>
            )}
            <button
              type="button"
              onClick={toggle}
              aria-label={t(playing ? "videoPause" : "videoPlay").replace("{name}", video.name)}
              className={`absolute inset-0 grid place-items-center cursor-pointer focus-visible:outline-2 focus-visible:-outline-offset-2 ${
                playing ? "opacity-0 group-hover:opacity-100 focus-visible:opacity-100" : ""
              }`}
            >
              <span className="grid place-items-center w-8 h-8 rounded-full bg-black/60 text-white">
                <Icon name={playing ? "pause" : "play"} size={16} />
              </span>
            </button>
            {percent !== null && (
              <span role="status" className="absolute bottom-1 start-1 px-1 rounded-xs bg-black/60 text-[0.625rem] text-white tabular-nums">
                {t("videoIndexing").replace("{percent}", String(percent))}
              </span>
            )}
            {failed && (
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
        )
      }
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
      <span className="absolute inset-0 grid place-items-center">
        <span className="grid place-items-center w-10 h-10 rounded-full bg-black/60 text-white">
          <Icon name="play" size={20} />
        </span>
      </span>
    </button>
  );
}

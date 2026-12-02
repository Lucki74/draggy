import { useEffect, useRef, useState } from "react";
import { draggyUrl } from "../appUrl";
import { Icon, IconButton } from "../ui";
import { MediaTile } from "../ui/ImagePreview";
import { loggedFetch, logSwallow } from "../logger";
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

/** Where a <video> plays a stored video. WebKitGTK's player reads no app scheme, so when draggy:// fails a blob: copy is tried. */
function useVideoSource(hash: string) {
  const address = draggyUrl(`video/${hash}`);
  const [src, setSrc] = useState(address);
  const [failed, setFailed] = useState(false);
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    return () => {
      live.current = false;
    };
  }, []);
  useEffect(
    () => () => {
      if (src !== address) URL.revokeObjectURL(src);
    },
    [src, address],
  );
  const onError = () => {
    if (src !== address) return setFailed(true);
    readStoredVideo(address)
      .catch((error) => logSwallow("video.copy", error, "the tile shows the name instead"))
      .then((blob) => {
        if (!live.current) return;
        if (blob) setSrc(URL.createObjectURL(blob));
        else setFailed(true);
      });
  };
  return { src, failed, onError };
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

/** The frames a video step looked at, small and in order. Frames not on hand, such as after a restart, are fetched once more. */
export function VideoStepFrames({ hash, times }: { hash: string; times: number[] }) {
  const [, redraw] = useState(0);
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
  return (
    <div className="flex flex-wrap gap-1.5">
      {times.map((time) => (
        <span key={time} className="flex flex-col items-center gap-0.5">
          <Thumb poster={videoFrameUrls.get(videoFrameKey(hash, time)) ?? null} className="h-12 w-20 rounded" />
          <span className="font-mono text-[0.6875rem] text-text-tertiary">{formatDuration(time)}</span>
        </span>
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
  const source = useVideoSource(video.hash);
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
              src={source.src}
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

/** A sent video: its poster with a play button, then an inline player served in ranges from storage. */
export function VideoTurnCard({ video, t }: { video: VideoRef; t: (key: string) => string }) {
  const poster = usePoster(video.hash);
  const [playing, setPlaying] = useState(false);
  const source = useVideoSource(video.hash);
  return (
    <figure className="flex flex-col gap-1 m-0 max-w-[360px]">
      {playing ? (
        <video
          src={source.src}
          onError={source.onError}
          poster={poster ?? undefined}
          controls
          autoPlay
          className="block w-[360px] max-h-[240px] rounded-sm border border-rule bg-black"
        />
      ) : (
        <button
          type="button"
          onClick={() => setPlaying(true)}
          aria-label={t("videoPlay").replace("{name}", video.name)}
          className="relative block w-[240px] h-[135px] rounded-sm overflow-hidden border border-rule hover:border-rule-strong focus-visible:outline-2 focus-visible:outline-offset-2 cursor-pointer"
        >
          <Thumb poster={poster} className="w-full h-full" />
          <span className="absolute inset-0 grid place-items-center">
            <span className="grid place-items-center w-10 h-10 rounded-full bg-black/60 text-white">
              <Icon name="play" size={20} />
            </span>
          </span>
        </button>
      )}
    </figure>
  );
}

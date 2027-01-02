import { useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from "react";
import { formatBytes } from "../formatBytes";
import { logSwallow } from "../logger";
import { soundItem, type MediaItem } from "../media/mediaItem";
import { useMediaSource } from "../media/mediaSource";
import { useMedia } from "../media/openMedia";
import type { SoundRef } from "../types";
import { Button, Icon, IconButton } from "../ui";
import { clockTime } from "./videoRef";
import { skipWords, useSoundWords, writeWords, type SoundWords } from "./soundWords";

type Translate = (key: string) => string;

/** How far one arrow key moves, in seconds. */
const KEY_STEP = 5;
/** WebKit fails a large file that is asked to start at its very end, so seeking stops this many seconds before. */
const END_GAP = 0.05;
const KEYS: Record<string, number> = { ArrowRight: KEY_STEP, ArrowUp: KEY_STEP, ArrowLeft: -KEY_STEP, ArrowDown: -KEY_STEP };

/** A sound on its card, the same in the composer, in the turn and in an answer: play, name, a line to seek and the time, with `children` below. */
export function SoundCard({ item, seconds = null, t, action, children }: { item: MediaItem; seconds?: number | null; t: Translate; action?: ReactNode; children?: ReactNode }) {
  const player = useRef<HTMLAudioElement>(null);
  const [playing, setPlaying] = useState(false);
  const [position, setPosition] = useState(0);
  const [measured, setMeasured] = useState(0);
  const source = useMediaSource(item);
  const { open } = useMedia();
  const { name } = item;
  const length = seconds ?? measured;

  const toggle = () => {
    const element = player.current;
    if (!element) return;
    if (!element.paused) return element.pause();
    if (length > 0 && length - element.currentTime < 2 * END_GAP) element.currentTime = 0;
    element.play().catch((error) => logSwallow("sound.play", error, "the player stays paused"));
  };
  const seek = (seconds: number) => {
    const to = Math.max(0, Math.min(length - END_GAP, seconds));
    if (player.current) player.current.currentTime = to;
    setPosition(to);
  };
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key === " ") toggle();
    else if (event.key in KEYS) seek((player.current?.currentTime ?? 0) + KEYS[event.key]);
    else return;
    event.preventDefault();
  };

  return (
    // Spans, since an answer places it inside a paragraph.
    <span role="group" aria-label={name} className="flex flex-col gap-1 w-[360px] max-w-full p-2 rounded-lg border border-rule bg-surface-tint text-[0.75rem] text-text-secondary">
      <audio
        ref={player}
        src={source.src ?? undefined}
        preload="metadata"
        onPlay={() => setPlaying(true)}
        onPause={() => setPlaying(false)}
        onTimeUpdate={(event) => setPosition(event.currentTarget.currentTime)}
        onDurationChange={({ currentTarget: { duration } }) => setMeasured(Number.isFinite(duration) ? duration : 0)}
        onError={source.onError}
      />
      <span className="flex items-center gap-2 text-[0.8125rem]">
        {source.failed ? (
          <span className="grid place-items-center size-6 shrink-0">
            <Icon name="waveform" size={16} />
          </span>
        ) : (
          <IconButton
            name={playing ? "pause" : "play"}
            size="sm"
            label={t(playing ? "videoPause" : "videoPlay").replace("{name}", name)}
            onClick={toggle}
          />
        )}
        <button
          type="button"
          title={name}
          onClick={(event) => {
            player.current?.pause();
            open(item, event.currentTarget);
          }}
          className={`min-w-0 cursor-pointer truncate rounded-xs text-start text-text-primary hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 ${source.failed ? "flex-1" : ""}`}
        >
          {name}
        </button>
        {!source.failed && (
          <input
            type="range"
            // Time runs to the right in every language, as in the system's players.
            dir="ltr"
            min={0}
            max={length}
            step="any"
            value={Math.min(position, length)}
            disabled={!length}
            onChange={(event) => seek(Number(event.target.value))}
            onKeyDown={onKeyDown}
            aria-label={t("soundPosition").replace("{name}", name)}
            aria-valuetext={t("soundAt").replace("{time}", clockTime(position)).replace("{length}", clockTime(length))}
            className="seek-line min-w-24 flex-1 rounded-xs focus-visible:outline-2 focus-visible:outline-offset-2"
            style={{ "--played": `${length ? (position / length) * 100 : 0}%` } as CSSProperties}
          />
        )}
        {length > 0 && (
          // As wide as the length from the start, so the line keeps its place while the time grows.
          <span className="shrink-0 text-end tabular-nums" style={{ minWidth: `${clockTime(length).length}ch` }}>
            {clockTime(position || length)}
          </span>
        )}
        {action}
      </span>
      {(source.failed || children) && (
        <span className="flex flex-col items-start gap-1 ps-8">
          {source.failed && <span role="status">{t("soundCannotPlay")}</span>}
          {children}
        </span>
      )}
    </span>
  );
}

/** What the model will get from a recording, said before it is sent. */
function wordsLine(sound: SoundRef, state: SoundWords | undefined, t: Translate): string {
  if (state?.status === "loading") return t("soundModelLoading").replace("{percent}", String(Math.round(state.percent)));
  if (state?.status === "writing") return t("soundWriting").replace("{percent}", String(Math.round(state.percent)));
  if (state?.status === "ask") return t("soundNeedsModel").replace("{size}", formatBytes(state.bytes));
  if (state?.status === "failed" && state.at === "download") return t("soundDownloadFailed");
  if (sound.words === undefined) return t("soundFailed");
  return t(sound.words ? "soundWordsReady" : "soundNoWords");
}

/** Composer tile of a recording: its player, and what the model gets from it. */
export function SoundTile({ sound, onDelete, t }: { sound: SoundRef; onDelete: () => void; t: Translate }) {
  const state = useSoundWords(sound.hash);
  return (
    <SoundCard item={soundItem(sound)} seconds={sound.duration_s} t={t} action={<IconButton name="x" size="sm" label={t("remove")} onClick={onDelete} />}>
      <span role="status">{wordsLine(sound, state, t)}</span>
      {(state?.status === "ask" || state?.status === "failed") && (
        <Button size="dense" variant="secondary" onClick={() => writeWords(sound.hash)}>
          {t(state.status === "ask" ? "soundDownload" : "retry")}
        </Button>
      )}
      {(state?.status === "loading" || state?.status === "writing") && (
        <Button size="dense" variant="secondary" onClick={() => skipWords(sound.hash)}>
          {t("stopTask")}
        </Button>
      )}
    </SoundCard>
  );
}

/** A sent recording: its player, and the words the model got in place of the sound. */
export function SoundTurnCard({ sound, t }: { sound: SoundRef; t: Translate }) {
  return (
    <SoundCard item={soundItem(sound)} seconds={sound.duration_s} t={t}>
      {sound.words ? (
        <details className="group/words w-full">
          <summary className="flex w-fit cursor-pointer select-none list-none items-center gap-1 rounded-xs hover:text-text-primary focus-visible:outline-2 focus-visible:outline-offset-2 [&::-webkit-details-marker]:hidden">
            <Icon name="caret-right" size={12} mirrored className="flex-shrink-0 transition-transform group-open/words:rotate-90" />
            {t("soundSentWords")}
          </summary>
          <p dir="auto" className="m-0 mt-1 max-h-60 overflow-y-auto text-[0.8125rem] whitespace-pre-wrap wrap-anywhere">{sound.words}</p>
        </details>
      ) : (
        <span>{t("soundSentNone")}</span>
      )}
    </SoundCard>
  );
}

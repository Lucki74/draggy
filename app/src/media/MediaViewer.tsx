import { useCallback, useContext, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { OpenOutsideContext } from "../chat/openFileContext";
import { uiFill, uiText } from "../i18n";
import { logSwallow, swallowed } from "../logger";
import { Icon, type IconName } from "../ui";
import type { ImageRecipe } from "../chat/ImageBatchDialog";
import { useModal } from "../ui/modal";
import { topModal } from "../ui/overlays";
import { isTab, modHeld, shortcutKey } from "../ui/shortcuts";
import { hostnameOf } from "../utils";
import { copyPicture } from "./copyPicture";
import { isVector, mediaKey, type MediaItem, type MediaKind } from "./mediaItem";
import { startsOnceLoaded, useMediaSource } from "./mediaSource";
import { savedAs } from "./saveMedia";
import { useGrowth } from "./useGrowth";
import { usePictureView } from "./usePictureView";

const ICONS: Record<MediaKind, IconName> = { image: "image", video: "film-strip", audio: "waveform" };
const COPIED_MS = 1600;

function CopyButton({ item, src }: { item: MediaItem; src: string }) {
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), COPIED_MS);
    return () => clearTimeout(timer);
  }, [copied]);
  const { source } = item;
  const copy = () => {
    // A web picture may not be read by the page, so its address is copied.
    const work =
      source.from === "web"
        ? navigator.clipboard.writeText(source.url).then(() => true, swallowed("media.copy", "clipboard may be blocked", false))
        : copyPicture(src);
    void work.then(setCopied);
  };
  return (
    <BarButton icon={copied ? "check" : "copy"} label={uiText(copied ? "imageCopied" : source.from === "web" ? "copyLink" : "copy")} onClick={copy} />
  );
}

/** A button of the bar with its word, which a narrow bar leaves out. */
function BarButton({ icon, label, onClick }: { icon: IconName; label: string; onClick: () => void }) {
  return (
    <button type="button" onClick={onClick} aria-label={label} title={label}>
      <Icon name={icon} size={16} />
      <span className="word">{label}</span>
    </button>
  );
}

/** Saves a copy where the user picks. A file that could not be written says why beside the button. */
function SaveButton({ item }: { item: MediaItem }) {
  const [problem, setProblem] = useState("");
  const copy = savedAs(item);
  const media = window.draggy?.media;
  if (!copy || !media) return null;
  const save = async () => {
    setProblem("");
    const answer = await media.save(copy.name, copy.source).catch((error: unknown) => ({ success: false as const, error: String(error) }));
    if (!answer.success) setProblem(uiFill("mediaNotSaved", { reason: answer.error }));
  };
  return (
    <>
      {problem && (
        <span role="alert" className="note truncate" title={problem}>
          {problem}
        </span>
      )}
      <BarButton icon="download-simple" label={uiText("save")} onClick={() => void save()} />
    </>
  );
}

/** What can be done with the file itself: its own program and its folder, or the browser for a web address. */
function FileButtons({ item, onClose }: { item: MediaItem; onClose: () => void }) {
  const openOutside = useContext(OpenOutsideContext);
  const { source } = item;
  if (source.from === "web") {
    return (
      <BarButton
        icon="arrow-square-out"
        label={uiText("openInBrowser")}
        onClick={() => {
          window.open(source.url, "_blank");
          onClose();
        }}
      />
    );
  }
  // On a phone the file lies on another computer, where nobody would see it open.
  if (!window.draggy || (source.from !== "created" && source.from !== "project") || !source.path) return null;
  const path = source.path;
  const reveal = () => {
    const shown = source.from === "project" ? window.draggy?.files?.reveal(source.workspaceId, path) : window.draggy?.revealCreatedFile(path);
    shown?.catch((error) => logSwallow("media.reveal", error, "the main process already logged this call"));
  };
  return (
    <>
      <BarButton icon="arrow-square-out" label={uiText("openFile")} onClick={() => openOutside(path, source.from === "project" ? source.workspaceId : undefined)} />
      <BarButton icon="folder-open" label={uiText("showInFolder")} onClick={reveal} />
    </>
  );
}

interface MediaViewerProps {
  items: MediaItem[];
  at: number;
  /** What the item on screen was opened from: it grows out of the picture in it and shrinks back. */
  opener: HTMLElement | null;
  leaving: boolean;
  onStep: (by: 1 | -1) => void;
  onClose: () => void;
  /** Opens variations of a picture drawn here. */
  onCompare: (recipe: ImageRecipe) => void;
}

/** A picture, a video or a sound over the whole window. Left and right go through the chat's others. */
export function MediaViewer({ items, at, opener, leaving, onStep, onClose, onCompare }: MediaViewerProps) {
  const item = items[at];
  const { kind, name } = item;
  const key = mediaKey(item);
  const rootRef = useRef<HTMLDivElement>(null);
  const boxRef = useRef<HTMLDivElement>(null);
  const playerRef = useRef<HTMLVideoElement>(null);
  const { src, failed, onError } = useMediaSource(item);

  // The thumbnail has the proportions before the picture itself has loaded, which is when it grows.
  const thumbnail = opener?.querySelector("img");
  const [loaded, setLoaded] = useState({ key: "", width: 0, height: 0 });
  const natural =
    loaded.key === key ? loaded : (item.size ?? { width: thumbnail?.naturalWidth ?? 0, height: thumbnail?.naturalHeight ?? 0 });
  const drawn = kind === "image" && isVector(item);
  const picture = usePictureView(natural, kind === "image" && !failed, drawn);
  const { setStage, view, fit } = picture;
  const sized = natural.width > 0 && natural.height > 0;
  const ready = sized && fit > 0;
  // Until a video can play its still stands there. WebKitGTK draws a crossed-out player while it fails over to a copy.
  const waits = kind === "video" && loaded.key !== key;

  useModal(!leaving, rootRef, onClose);
  useGrowth(boxRef, opener, ready && !failed, leaving);
  useEffect(() => {
    if (leaving) playerRef.current?.pause();
  }, [leaving]);
  // WebKit keeps a whole film with its player after that is gone, so its address is taken away.
  useEffect(() => {
    const player = playerRef.current;
    return () => {
      if (!player || player.isConnected) return;
      player.removeAttribute("src");
      player.load();
    };
  }, [key]);

  const [shownKey, setShownKey] = useState(key);
  if (shownKey !== key) {
    setShownKey(key);
    picture.reset();
  }

  useEffect(() => {
    if (leaving) return;
    // What these shortcuts of the app change lies behind the viewer.
    const giveWay = (event: KeyboardEvent) => {
      const changesPage = (modHeld(event) && /^[bknop/]$/.test(shortcutKey(event))) || (event.ctrlKey && isTab(event));
      if (changesPage && !event.altKey && topModal() === rootRef.current) onClose();
    };
    // Heard first: the app's own listener would already have changed the page.
    window.addEventListener("keydown", giveWay, true);
    return () => window.removeEventListener("keydown", giveWay, true);
  }, [leaving, onClose]);

  useEffect(() => {
    if (leaving) return;
    const onKeyDown = (event: KeyboardEvent) => {
      // Ctrl or Cmd with these keys belongs to the window, whose zoom is one of them.
      if (event.ctrlKey || event.metaKey || event.altKey || topModal() !== rootRef.current) return;
      const player = playerRef.current;
      const onPlayer = event.target === player;
      if (event.key === " " && player && !(event.target instanceof HTMLButtonElement)) {
        if (player.paused) player.play().catch((error) => logSwallow("media.play", error, "it stays paused"));
        else player.pause();
      } else if (kind === "image" && picture.press(event.key)) {
        // Done by the picture.
      } else if ((event.key === "ArrowLeft" || event.key === "ArrowRight") && !onPlayer) {
        const rightToLeft = rootRef.current !== null && getComputedStyle(rootRef.current).direction === "rtl";
        onStep((event.key === "ArrowRight") !== rightToLeft ? 1 : -1);
      } else return;
      event.preventDefault();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  });

  // An SVG may name no size of its own.
  const measure = useCallback(
    ({ naturalWidth, naturalHeight }: HTMLImageElement) => setLoaded({ key, width: naturalWidth || 512, height: naturalHeight || 512 }),
    [key],
  );
  // WebKit gives an SVG on the page the size it is drawn at, so a copy that is not drawn is asked.
  useEffect(() => {
    if (!drawn || !src) return;
    const copy = new Image();
    copy.onload = () => measure(copy);
    copy.src = src;
    return () => {
      copy.onload = null;
    };
  }, [drawn, src, measure]);

  const layer = leaving ? "leave" : "arrive";
  // Pressing play in the chat opened it. One that is stepped to waits.
  const startsItself = opener !== null;
  const waitsForStart = startsOnceLoaded(src);
  const player = {
    ref: playerRef,
    src: src ?? undefined,
    controls: true,
    autoPlay: startsItself && !waitsForStart,
    onError,
    "aria-label": name,
  };
  const { source } = item;

  // In the body, so no transformed ancestor in the chat can shrink it to its own size.
  return createPortal(
    <div
      ref={rootRef}
      role="dialog"
      aria-modal="true"
      aria-label={name}
      aria-hidden={leaving || undefined}
      inert={leaving}
      className="media-viewer"
    >
      <div className={`scrim ${layer}`} onClick={onClose} />
      <div
        ref={setStage}
        data-autofocus
        data-testid="media-stage"
        tabIndex={-1}
        className={`stage${picture.dragging ? " dragging" : ""}`}
        onClick={(event) => {
          if (event.target === event.currentTarget && !picture.dragged) onClose();
        }}
        {...(kind === "image" ? picture.drag : {})}
      >
        {failed ? (
          <div className="unshown arrive" role="note">
            <Icon name={ICONS[kind]} size={32} />
            <b>{name}</b>
            <span>{uiText("mediaUnavailable")}</span>
            <span className="actions">
              <SaveButton key={key} item={item} />
              <FileButtons item={item} onClose={onClose} />
            </span>
          </div>
        ) : kind === "audio" ? (
          <div className={`sound ${layer}`}>
            <Icon name="waveform" size={32} />
            <audio key={key} {...player} />
          </div>
        ) : (
          <div
            ref={boxRef}
            className={`box${thumbnail ? "" : ` ${layer}`}`}
            style={{
              width: natural.width * fit,
              height: natural.height * fit,
              visibility: ready ? undefined : "hidden",
              background: waits && thumbnail ? `center / cover url("${thumbnail.src}")` : undefined,
            }}
          >
            {kind === "video" ? (
              <video
                key={key}
                {...player}
                playsInline
                preload={waitsForStart ? "metadata" : undefined}
                onLoadedData={(event) => {
                  if (startsItself && waitsForStart) event.currentTarget.play().catch((error) => logSwallow("media.play", error, "it stays paused"));
                }}
                style={waits ? { visibility: "hidden" } : undefined}
                poster={thumbnail?.src}
                onLoadedMetadata={(event) => {
                  const video = event.currentTarget;
                  if (item.startAt) video.currentTime = item.startAt;
                  // A file with sound only has no picture to size by.
                  setLoaded({ key, width: video.videoWidth || 640, height: video.videoHeight || 360 });
                }}
              />
            ) : (
              src && (
                <img
                  key={key}
                  src={src}
                  alt={name}
                  draggable={false}
                  referrerPolicy="no-referrer"
                  onError={onError}
                  onLoad={drawn ? undefined : (event) => measure(event.currentTarget)}
                  onDoubleClick={() => (picture.fitted ? picture.showActual() : picture.showFit())}
                  className={picture.glides || leaving ? "glides" : undefined}
                  style={leaving || !ready ? undefined : { transform: `translate(${view.x}px, ${view.y}px) scale(${view.scale / fit})` }}
                />
              )
            )}
          </div>
        )}
        {!failed && (kind === "audio" ? !src : !ready || waits) && <Icon name="circle-notch" size={24} className="loading animate-spin" />}
      </div>

      {at > 0 && (
        <button type="button" className={`step back ${layer}`} aria-label={uiText("mediaPrevious")} title={uiText("mediaPrevious")} onClick={() => onStep(-1)}>
          <Icon name="caret-left" size={20} mirrored />
        </button>
      )}
      {at < items.length - 1 && (
        <button type="button" className={`step on ${layer}`} aria-label={uiText("mediaNext")} title={uiText("mediaNext")} onClick={() => onStep(1)}>
          <Icon name="caret-right" size={20} mirrored />
        </button>
      )}

      <div className={`bar ${layer}`}>
        <b className="truncate" aria-live="polite">{name}</b>
        {source.from === "web" && <span className="note">{hostnameOf(source.url)}</span>}
        {items.length > 1 && <span className="note">{`${at + 1} / ${items.length}`}</span>}
        <span className="flex-1" />
        {!failed && kind === "image" && (
          <>
            <button type="button" onClick={picture.zoomOut} aria-label={uiText("zoomOut")} title={`${uiText("zoomOut")} (-)`}>
              <span aria-hidden="true" className="text-base leading-none">−</span>
            </button>
            <button
              type="button"
              className="level"
              onClick={picture.fitted ? picture.showActual : picture.showFit}
              aria-label={uiText("lightboxFit")}
              title={uiText("lightboxFitHint")}
            >
              {Math.round(view.scale * 1000) / 10}%
            </button>
            <button type="button" onClick={picture.zoomIn} aria-label={uiText("zoomIn")} title={`${uiText("zoomIn")} (+)`}>
              <Icon name="plus" size={16} />
            </button>
            {src && <CopyButton key={key} item={item} src={src} />}
            {item.recipe && (
              <BarButton icon="table" label={uiText("imageBatchTitle")} onClick={() => item.recipe && onCompare(item.recipe)} />
            )}
          </>
        )}
        {!failed && (
          <>
            <SaveButton key={`save ${key}`} item={item} />
            <FileButtons item={item} onClose={onClose} />
          </>
        )}
        <button type="button" onClick={onClose} aria-label={uiText("closeDialog")} title={`${uiText("closeDialog")} (Esc)`}>
          <Icon name="x" size={16} />
        </button>
      </div>
    </div>,
    document.body,
  );
}

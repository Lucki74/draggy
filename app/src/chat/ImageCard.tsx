import { useState } from "react";
import ReactMarkdown from "react-markdown";
import type { ImageStepInfo, SearchStep } from "../types";
import { INLINE_COMPONENTS, REHYPE_PLUGINS, REMARK_PLUGINS } from "./markdown";
import { StepLine } from "./StepLine";
import { useRow } from "./transcriptView";
import { NoiseThumb } from "./NoiseThumb";
import { generatedItem, type MediaItem } from "../media/mediaItem";
import { useMediaSource } from "../media/mediaSource";
import { useMedia } from "../media/openMedia";
import ErrorHelpButton from "./ErrorHelpButton";

/** A picture from the local image engine as one step of the work: a line saying what it is doing, a small
 * placeholder while it draws, then the thumbnail that opens it full screen. */

const RUNNING: ImageStepInfo["status"][] = ["loading-model", "queued", "generating"];

interface ImageCardProps {
  step: SearchStep;
  t: (key: string) => string;
  /** Shows this picture instead of reading the file, for the gallery and tests where none is on disk. */
  previewSrc?: string;
}

export default function ImageCard({ step, t, previewSrc }: ImageCardProps) {
  const info = step.image;
  const { open } = useMedia();
  const made = info ? generatedItem(info) : null;
  const item: MediaItem | null = made && previewSrc ? { ...made, source: { from: "inline", dataUrl: previewSrc } } : made;
  // A picture the page cannot load is never drawn as a broken-image icon.
  const { src, failed: unloadable, onError } = useMediaSource(item);
  // The picture fades in from the cloud only when it arrives, never when an old chat is opened.
  const [reveal] = useState(() => Boolean(info && RUNNING.includes(info.status)));
  // The answer shows the picture itself, so the step keeps its thumbnail folded away until asked.
  const row = useRow("quiet");

  if (!info) return null;

  const running = RUNNING.includes(info.status);
  const interrupted = info.status === "cancelled" && info.finishedAt === undefined;

  const verb =
    info.status === "loading-model"
      ? t("imageStepLoading")
      : info.status === "queued"
        ? t("imageStepQueued")
        : info.status === "generating"
          ? t("imageStepGenerating")
          : info.status === "error"
            ? t("imageStepFailed")
            : info.status === "cancelled"
              ? t("imageStepStopped")
              : t("imageStepDone");
  const target = info.status === "loading-model" || info.status === "queued" ? undefined : info.prompt;
  const meta = interrupted ? t("imageInterrupted") : unloadable ? t("imageUnavailable") : undefined;
  const shownThumb =
    item && src ? (
      <button
        type="button"
        className={`img-thumb${reveal ? " reveal" : ""}`}
        aria-label={`${t("imageEnlarge")}: ${item.name}`}
        onClick={(event) => open(item, event.currentTarget)}
      >
        <img src={src} alt={info.prompt} onError={onError} />
        <span className="htitle">{item.name}</span>
      </button>
    ) : undefined;

  return (
    <div className="img-step" data-testid="image-card">
      <StepLine
        row={row}
        verb={verb}
        target={target}
        meta={meta}
        failed={unloadable}
        active={running}
        whole
        details={shownThumb}
        actions={
          info.status === "generating" && info.requestId ? (
            <button type="button" className="img-stop" onClick={() => void window.draggy?.sd?.cancel(info.requestId as string)}>
              {t("imageStop")}
            </button>
          ) : undefined
        }
        t={t}
      />

      {running && (
        <div className="img-thumb wait" role="status" aria-label={verb}>
          <NoiseThumb dim={info.status !== "generating"} />
        </div>
      )}

      {info.status === "done" && info.referenceDropped && (
        <p role="note" className="img-err">
          {t("imageReferenceDropped")}
        </p>
      )}

      {info.status === "error" && info.error && (
        <div className="img-err markdown-inline" role="status">
          <ReactMarkdown remarkPlugins={REMARK_PLUGINS} rehypePlugins={REHYPE_PLUGINS} components={INLINE_COMPONENTS}>
            {info.error}
          </ReactMarkdown>
          <ErrorHelpButton text={info.error} t={t} />
        </div>
      )}
    </div>
  );
}

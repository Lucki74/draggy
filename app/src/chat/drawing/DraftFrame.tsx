import { useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState, type Ref } from "react";
import { swallowed } from "../../logger";
import { emptyPage, setFonts, withFirstLook } from "../htmlDrawing";
import { useTextSize, useThemeKey } from "../useThemeKey";
import type { Draft } from "./draft";
import { FRAME, type FrameProps } from "./frames";

export type DraftHandle = Pick<FrameProps, "holdScenes">;

/** What has just become visible reaches the screen a few pictures late, a scene above all. */
const LATE_PICTURES = 4;

interface DraftFrameProps {
  source: string;
  isWriting: boolean;
  /** The finished page shows now, and only what is grey here fades. */
  isLeaving: boolean;
  hasLeft: boolean;
  /** Nothing of it lies over the page any more. */
  onLeft: () => void;
  isStill: boolean;
  height: number;
  /** Tells how tall the drawing is by now and how tall a window it needs, and what is being made. */
  onHeight: (height: number, window: number) => void;
  onLabel: (label: string) => void;
  ref: Ref<DraftHandle>;
}

/** The drawing while it is written. Nobody can press or select anything in it. */
export function DraftFrame({ source, isWriting, isLeaving, hasLeft, onLeft, isStill, height, onHeight, onLabel, ref }: DraftFrameProps) {
  const frame = useRef<HTMLIFrameElement>(null);
  const layer = useRef<HTMLDivElement>(null);
  const draft = useRef<Draft>(undefined);
  const theme = useThemeKey();
  const textSize = useTextSize();
  const [isReady, setIsReady] = useState(false);
  const page = useMemo(() => withFirstLook(emptyPage()), []);
  useEffect(() => () => draft.current?.end(), []);
  useImperativeHandle(ref, () => ({ holdScenes: async () => (await draft.current?.holdScenes()) ?? [] }), []);

  const tellHeight = useCallback(() => {
    const height = draft.current?.height() ?? 0;
    onHeight(height, draft.current?.window() ?? height);
  }, [onHeight]);

  const begin = async () => {
    const element = frame.current;
    if (!element?.contentDocument || draft.current) return;
    const [{ createDraft }] = await Promise.all([import("./draft"), setFonts(element.contentDocument)]);
    if (frame.current !== element || !element.contentDocument || !layer.current) return;
    draft.current = createDraft(element, { layer: layer.current, isStill, onHeight: () => tellHeight() });
    setIsReady(true);
  };

  useEffect(() => {
    if (isReady) draft.current?.repaint();
  }, [isReady, theme, textSize]);

  useEffect(() => {
    if (!isReady || !draft.current) return;
    try {
      const label = draft.current.write(source, isWriting);
      if (isWriting) onLabel(label);
      tellHeight();
    } catch (error) {
      swallowed("widgets", "the drawing shows what it has until the page is finished")(error);
    }
  }, [isReady, source, isWriting, tellHeight, onLabel]);

  useEffect(() => {
    if (!isLeaving) return;
    draft.current?.leave();
    let left = LATE_PICTURES;
    let next = requestAnimationFrame(function wait() {
      left -= 1;
      if (left > 0) next = requestAnimationFrame(wait);
      else onLeft();
    });
    return () => cancelAnimationFrame(next);
  }, [isLeaving, onLeft]);

  return (
    <>
      <iframe
        ref={frame}
        // Never allow-scripts. The origin is only here for the app to put the parts in.
        sandbox="allow-same-origin"
        srcDoc={page}
        title=""
        aria-hidden="true"
        tabIndex={-1}
        onLoad={() => void begin().catch(swallowed("widgets", "the drawing appears when it is finished"))}
        className={`${FRAME} pointer-events-none`}
        style={{ height }}
      />
      <div ref={layer} aria-hidden="true" className={`pointer-events-none absolute inset-x-0 top-0 ${hasLeft ? "hidden" : ""}`} />
    </>
  );
}

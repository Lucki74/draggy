import { useEffect, useMemo, useRef, useState } from "react";
import { swallowed } from "../../logger";
import { emptyPage, setFonts, withFirstLook } from "../htmlDrawing";
import { useTextSize, useThemeKey } from "../useThemeKey";
import type { Draft } from "./draft";
import { FRAME } from "./frames";

interface DraftFrameProps {
  source: string;
  isWriting: boolean;
  /** The finished page shows now, and only what is grey here fades. */
  isLeaving: boolean;
  isStill: boolean;
  height: number;
  /** Tells how tall the drawing is by now, and what is being made. */
  onHeight: (height: number) => void;
  onLabel: (label: string) => void;
}

/** The drawing while it is written. Nobody can press or select anything in it. */
export function DraftFrame({ source, isWriting, isLeaving, isStill, height, onHeight, onLabel }: DraftFrameProps) {
  const frame = useRef<HTMLIFrameElement>(null);
  const draft = useRef<Draft>(undefined);
  const theme = useThemeKey();
  const textSize = useTextSize();
  const [isReady, setIsReady] = useState(false);
  const page = useMemo(() => withFirstLook(emptyPage()), []);
  useEffect(() => () => draft.current?.end(), []);

  const begin = async () => {
    const element = frame.current;
    if (!element?.contentDocument || draft.current) return;
    const [{ createDraft }] = await Promise.all([import("./draft"), setFonts(element.contentDocument)]);
    if (frame.current !== element || !element.contentDocument) return;
    draft.current = createDraft(element, { isStill, onHeight: () => onHeight(draft.current?.height() ?? 0) });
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
      onHeight(draft.current.height());
    } catch (error) {
      swallowed("widgets", "the drawing shows what it has until the page is finished")(error);
    }
  }, [isReady, source, isWriting, onHeight, onLabel]);

  useEffect(() => {
    if (isLeaving) draft.current?.leave();
  }, [isLeaving]);

  return (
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
  );
}

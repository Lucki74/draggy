import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { swallowed } from "../../logger";
import { drawingHeight, paintDrawing, setFonts, withFirstLook } from "../htmlDrawing";
import { useTextSize, useThemeKey } from "../useThemeKey";
import { FRAME, type FrameProps } from "./frames";

/** A page of a reply without its scripts, in a frame that runs nothing and loads nothing. */
export function StillFrame({ page, height, isHidden, onHeight, onShown, t }: FrameProps & { page: string }) {
  const frame = useRef<HTMLIFrameElement>(null);
  const theme = useThemeKey();
  const textSize = useTextSize();
  // Read once: other colours are set in the page that is there, which would load again if this changed.
  const firstPage = useMemo(() => withFirstLook(page), [page]);
  const [loads, setLoads] = useState(0);

  const fit = useCallback(() => {
    if (!frame.current) return;
    const box = frame.current.parentElement!;
    const scrolled = box.scrollTop;
    const next = drawingHeight(frame.current);
    box.scrollTop = scrolled;
    onHeight(next);
  }, [onHeight]);

  useEffect(() => {
    const drawn = frame.current?.contentDocument;
    if (loads === 0 || !drawn?.body) return;
    paintDrawing(drawn);
    fit();
    setFonts(drawn).then((isNew) => isNew && fit(), swallowed("widgets", "the drawing keeps the system's font"));
  }, [loads, theme, textSize, fit]);

  useEffect(() => {
    if (loads === 1) onShown();
  }, [loads, onShown]);

  useEffect(() => {
    const drawn = frame.current?.contentDocument;
    if (loads === 0 || !frame.current || !drawn?.body) return;
    // A narrower column or an opened <details> changes the height.
    const observer = new ResizeObserver(fit);
    observer.observe(frame.current.parentElement!);
    observer.observe(drawn.body);
    return () => observer.disconnect();
  }, [loads, fit]);

  const isSeen = loads > 0 && !isHidden;
  return (
    <iframe
      ref={frame}
      // Never allow-scripts. The origin is only here for the app to read the height and set the colours.
      sandbox="allow-same-origin"
      srcDoc={firstPage}
      title={t("preview")}
      inert={!isSeen}
      onLoad={() => setLoads((count) => count + 1)}
      className={`${FRAME} ${isSeen ? "" : "opacity-0"}`}
      style={{ height }}
    />
  );
}

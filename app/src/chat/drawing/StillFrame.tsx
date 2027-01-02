import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { swallowed } from "../../logger";
import { drawingHeight, paintDrawing, setFonts, withFirstLook, type HtmlDrawing } from "../htmlDrawing";
import { useTextSize, useThemeKey } from "../useThemeKey";
import { fitTables } from "./fit";
import { FRAME, type FrameProps } from "./frames";
import type { SceneLayer } from "./sceneLayer";
import { unstackScenes } from "./unstackScenes";

interface StillFrameProps extends FrameProps {
  source: string;
  drawing: HtmlDrawing;
  /** The person wants no motion, so the light of a scene is there at once. */
  isStill: boolean;
}

/** A page of a reply without its scripts, in a frame that runs nothing and loads nothing. */
export function StillFrame({ source, drawing: { page, hasScene }, isStill, height, isHidden, isClear, onHeight, holdScenes, onShown, t }: StillFrameProps) {
  const frame = useRef<HTMLIFrameElement>(null);
  const layer = useRef<HTMLDivElement>(null);
  const scenes = useRef<SceneLayer>(undefined);
  const theme = useThemeKey();
  const textSize = useTextSize();
  // Read once: other colours are set in the page that is there, which would load again if this changed.
  const firstPage = useMemo(() => withFirstLook(page), [page]);
  const [loads, setLoads] = useState(0);
  const [hasScenes, setHasScenes] = useState(false);

  const fit = useCallback(() => {
    if (!frame.current) return;
    const box = frame.current.parentElement!;
    const scrolled = box.scrollTop;
    if (frame.current.contentDocument) fitTables(frame.current.contentDocument);
    const next = drawingHeight(frame.current);
    box.scrollTop = scrolled;
    onHeight(next);
    // Not at once: this also runs while the engine tells the sizes of things.
    requestAnimationFrame(() => scenes.current?.follow());
  }, [onHeight]);

  useEffect(() => {
    const drawn = frame.current?.contentDocument;
    if (loads === 0 || !drawn?.body) return;
    if (hasScene) unstackScenes(drawn);
    paintDrawing(drawn);
    fit();
    scenes.current?.repaint();
    setFonts(drawn).then((isNew) => isNew && fit(), swallowed("widgets", "the drawing keeps the system's font"));
  }, [loads, theme, textSize, hasScene, fit]);

  useEffect(() => {
    if (loads !== 1) return;
    if (!hasScene) return onShown();
    let isGone = false;
    /** Nothing in this frame can draw, so the app does. A scene stands still and can be turned by hand. */
    const showScenes = async () => {
      const [states, { createSceneLayer }, { readPage }] = await Promise.all([holdScenes(), import("./sceneLayer"), import("./unfinished")]);
      const drawn = frame.current?.contentDocument;
      const written = readPage(source, false)?.page.querySelectorAll("a-scene");
      if (isGone || !drawn || !layer.current || !written) return;
      const own = createSceneLayer(layer.current, true, !isStill);
      scenes.current = own;
      const places = [...drawn.querySelectorAll<HTMLElement>("a-scene")].slice(0, written.length);
      await Promise.all(places.map((place, index) => own.show(place, written[index], states[index])));
      setHasScenes(true);
    };
    showScenes().catch(swallowed("widgets", "the drawing goes without its scene")).finally(() => isGone || onShown());
    return () => {
      isGone = true;
      scenes.current?.end();
      scenes.current = undefined;
    };
  }, [loads, source, hasScene, isStill, holdScenes, onShown]);

  useEffect(() => {
    const drawn = frame.current?.contentDocument;
    if (loads === 0 || !frame.current || !drawn?.body) return;
    // A narrower column or an opened <details> changes the height.
    const observer = new ResizeObserver(fit);
    observer.observe(frame.current.parentElement!);
    observer.observe(drawn.body);
    return () => observer.disconnect();
  }, [loads, fit]);

  useEffect(() => {
    if (hasScenes && isClear) scenes.current?.begin();
  }, [hasScenes, isClear]);

  const isSeen = loads > 0 && !isHidden;
  return (
    <>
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
      {hasScene ? <div ref={layer} inert={!isSeen} className={`absolute inset-x-0 top-0 ${isSeen ? "" : "opacity-0"}`} /> : null}
    </>
  );
}

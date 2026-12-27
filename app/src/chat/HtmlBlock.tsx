import { memo, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Icon } from "../ui";
import { translate } from "../i18n";
import { swallowed } from "../logger";
import { CodeBlock, HEADER_BUTTON, MarkdownPre } from "./CodeBlock";
import { readFence } from "./codeFence";
import { DrawingBox } from "./drawing/DrawingBox";
import { heightOf, rememberHeight } from "./drawing/heights";
import { LiveDrawing, type NoScripts } from "./drawing/LiveDrawing";
import { useDrawingScripts, useStartsDrawn } from "./drawing/scripts";
import { drawHtml, drawingHeight, paintDrawing, setFonts, withFirstLook } from "./htmlDrawing";
import { MermaidStreamingContext } from "./mermaidStreaming";
import { useTextSize, useThemeKey } from "./useThemeKey";

/** An ```html or ```svg block of a reply: the picture by default, the code on request. */

const DRAWN = new Set(["html", "svg"]);
const MAX_HEIGHT = 480;

interface DrawingProps {
  page: string;
  /** A line below the drawing. */
  note: string | null;
  t: (key: string) => string;
}

function Drawing({ page, note, t }: DrawingProps) {
  const frame = useRef<HTMLIFrameElement>(null);
  const theme = useThemeKey();
  const textSize = useTextSize();
  const [height, setHeight] = useState(() => heightOf(page) ?? 0);
  // Read once: other colours are set in the page that is there, which would load again if this changed.
  const firstPage = useMemo(() => withFirstLook(page), [page]);
  const [loads, setLoads] = useState(0);

  const fit = useCallback(() => {
    if (!frame.current) return;
    const box = frame.current.parentElement!;
    const scrolled = box.scrollTop;
    const next = drawingHeight(frame.current);
    box.scrollTop = scrolled;
    rememberHeight(page, next);
    setHeight(next);
  }, [page]);

  useEffect(() => {
    const drawn = frame.current?.contentDocument;
    if (loads === 0 || !drawn?.body) return;
    paintDrawing(drawn);
    fit();
    setFonts(drawn).then((isNew) => isNew && fit(), swallowed("widgets", "the drawing keeps the system's font"));
  }, [loads, theme, textSize, fit]);

  useEffect(() => {
    const drawn = frame.current?.contentDocument;
    if (loads === 0 || !frame.current || !drawn?.body) return;
    // A narrower column or an opened <details> changes the height.
    const observer = new ResizeObserver(fit);
    observer.observe(frame.current.parentElement!);
    observer.observe(drawn.body);
    return () => observer.disconnect();
  }, [loads, fit]);

  return (
    <DrawingBox height={height} limit={MAX_HEIGHT} note={note} t={t}>
      {(full) => (
        <iframe
          ref={frame}
          // Never allow-scripts. The origin is only here for the app to read the height and set the colours.
          sandbox="allow-same-origin"
          srcDoc={firstPage}
          title={t("preview")}
          onLoad={() => setLoads((count) => count + 1)}
          className={`absolute inset-x-0 top-0 w-full border-0 ${loads > 0 ? "" : "opacity-0"}`}
          style={{ height: full }}
        />
      )}
    </DrawingBox>
  );
}

export const HtmlBlock = memo(function HtmlBlock({ language, value }: { language: string; value: string }) {
  const drawing = useMemo(() => drawHtml(value), [value]);
  const startsDrawn = useStartsDrawn();
  const runs = useDrawingScripts();
  const [isDrawn, setIsDrawn] = useState(() => startsDrawn(drawing));
  const [failure, setFailure] = useState<NoScripts>();
  const lang = document.documentElement.lang || "en";
  const t = (key: string) => translate(lang, key);
  if (!drawing) return <CodeBlock language={language} value={value} />;

  const drawn =
    drawing.hasScripts && runs && !failure ? (
      <LiveDrawing source={value} t={t} onFail={setFailure} />
    ) : (
      <Drawing page={drawing.page} note={drawing.hasScripts ? t(failure ?? "htmlScriptsOff") : null} t={t} />
    );

  return (
    <CodeBlock
      language={language}
      value={value}
      actions={
        <button type="button" onClick={() => setIsDrawn(!isDrawn)} className={HEADER_BUTTON}>
          <Icon name={isDrawn ? "code" : "eye"} size={14} />
          <span>{t(isDrawn ? "htmlShowCode" : "preview")}</span>
        </button>
      }
      drawn={isDrawn ? drawn : undefined}
    />
  );
});

export function HtmlPre({ children }: { children?: ReactNode }) {
  const isWriting = useContext(MermaidStreamingContext);
  const fence = readFence(children);
  if (isWriting || !fence || !DRAWN.has(fence.language)) return <MarkdownPre>{children}</MarkdownPre>;
  return (
    <pre>
      <HtmlBlock key={fence.value} {...fence} />
    </pre>
  );
}

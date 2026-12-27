import { memo, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Icon } from "../ui";
import { translate } from "../i18n";
import { CodeBlock, HEADER_BUTTON, MarkdownPre } from "./CodeBlock";
import { readFence } from "./codeFence";
import { drawHtml, drawingHeight, paintDrawing, withFirstLook } from "./htmlDrawing";
import { MermaidStreamingContext } from "./mermaidStreaming";
import { useTextSize, useThemeKey } from "./useThemeKey";

/** An ```html or ```svg block of a reply: the picture by default, the code on request. What is left of a page without
 * its scripts looks broken, so one that has some starts with its code. */

const DRAWN = new Set(["html", "svg"]);
/** Taller than this, a drawing scrolls in its box until the user asks for all of it. */
const MAX_HEIGHT = 480;
const MAX_FULL_HEIGHT = 6000;

/** How tall each drawing was, so a row that is built again does not jump. */
const heights = new Map<string, number>();
const HEIGHTS_KEPT = 100;

function remember(page: string, height: number) {
  heights.delete(page);
  heights.set(page, height);
  if (heights.size > HEIGHTS_KEPT) heights.delete(heights.keys().next().value!);
}

interface DrawingProps {
  page: string;
  hasScripts: boolean;
  t: (key: string) => string;
}

function Drawing({ page, hasScripts, t }: DrawingProps) {
  const frame = useRef<HTMLIFrameElement>(null);
  const theme = useThemeKey();
  const textSize = useTextSize();
  const [height, setHeight] = useState(() => heights.get(page) ?? 0);
  // Read once: other colours are set in the page that is there, which would load again if this changed.
  const firstPage = useMemo(() => withFirstLook(page), [page]);
  const [isWhole, setIsWhole] = useState(false);
  const [loads, setLoads] = useState(0);

  const fit = useCallback(() => {
    if (!frame.current) return;
    const box = frame.current.parentElement!;
    const scrolled = box.scrollTop;
    const next = drawingHeight(frame.current);
    box.scrollTop = scrolled;
    remember(page, next);
    setHeight(next);
  }, [page]);

  useEffect(() => {
    const drawn = frame.current?.contentDocument;
    if (loads === 0 || !drawn?.body) return;
    paintDrawing(drawn);
    fit();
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

  // The frame is as tall as its page and the box around it scrolls: a page centred in a frame too short for it would lose its top.
  const full = Math.min(height, MAX_FULL_HEIGHT);
  const isLong = height > MAX_HEIGHT;
  const isCut = isLong && !isWhole;

  return (
    <>
      {/* The frame is measured without a height of its own, and the text below must not move with it. */}
      <div className={`relative ${isCut ? "overflow-y-scroll" : ""}`} style={{ height: isCut ? MAX_HEIGHT : full }}>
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
      </div>
      {hasScripts || isLong ? (
        <div data-copy-skip className="flex items-center justify-between min-h-9 ps-4 pe-2 border-t border-rule font-sans text-[0.75rem] text-text-secondary">
          <span>{hasScripts ? t("htmlScriptsOff") : null}</span>
          {isLong ? (
            <button type="button" aria-expanded={isWhole} onClick={() => setIsWhole(!isWhole)} className={HEADER_BUTTON}>
              {t(isWhole ? "htmlShowLess" : "htmlShowAll")}
            </button>
          ) : null}
        </div>
      ) : null}
    </>
  );
}

export const HtmlBlock = memo(function HtmlBlock({ language, value }: { language: string; value: string }) {
  const drawing = useMemo(() => drawHtml(value), [value]);
  const [isDrawn, setIsDrawn] = useState(Boolean(drawing?.isFinished && !drawing.hasScripts));
  const lang = document.documentElement.lang || "en";
  const t = (key: string) => translate(lang, key);
  if (!drawing) return <CodeBlock language={language} value={value} />;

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
      drawn={isDrawn ? <Drawing page={drawing.page} hasScripts={drawing.hasScripts} t={t} /> : undefined}
    />
  );
});

export function HtmlPre({ children }: { children?: ReactNode }) {
  const isWriting = useContext(MermaidStreamingContext);
  const fence = readFence(children);
  if (isWriting || !fence || !DRAWN.has(fence.language)) return <MarkdownPre>{children}</MarkdownPre>;
  return (
    <pre>
      <HtmlBlock {...fence} />
    </pre>
  );
}

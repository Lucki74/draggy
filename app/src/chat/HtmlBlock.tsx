import { memo, useContext, useMemo, useState, type ReactNode } from "react";
import { Icon } from "../ui";
import { translate } from "../i18n";
import { CodeBlock, HEADER_BUTTON, MarkdownPre } from "./CodeBlock";
import { DRAWN_LANGUAGES, isClosedFence, readFence } from "./codeFence";
import { PageDrawing } from "./drawing/PageDrawing";
import { useShowsWhileWriting, useStartsDrawn } from "./drawing/scripts";
import { drawHtml } from "./htmlDrawing";
import { MermaidStreamingContext } from "./mermaidStreaming";

/** An ```html or ```svg block of a reply: the picture by default, the code on request. */

interface HtmlBlockProps {
  language: string;
  value: string;
  /** More of it is still to come. */
  isWriting?: boolean;
}

export const HtmlBlock = memo(function HtmlBlock({ language, value, isWriting = false }: HtmlBlockProps) {
  const drawing = useMemo(() => (isWriting ? null : drawHtml(value)), [value, isWriting]);
  const showsWhileWriting = useShowsWhileWriting();
  const startsDrawn = useStartsDrawn();
  // What the user asked for with the button. Until then the page and the settings decide.
  const [asked, setAsked] = useState<boolean>();
  const showing = isWriting ? showsWhileWriting(value) : startsDrawn(drawing) ? "drawing" : "code";
  const isDrawn = asked ?? showing !== "code";
  const lang = document.documentElement.lang || "en";
  const t = (key: string) => translate(lang, key);
  if (!drawing && !isWriting) return <CodeBlock language={language} value={value} />;
  // Neither code nor a drawing for a moment, so that it does not turn from one into the other.
  if (asked === undefined && showing === "nothing") return null;

  return (
    <CodeBlock
      language={language}
      value={value}
      live={isWriting}
      actions={
        <button type="button" onClick={() => setAsked(!isDrawn)} className={HEADER_BUTTON}>
          <Icon name={isDrawn ? "code" : "eye"} size={14} />
          <span>{t(isDrawn ? "htmlShowCode" : "preview")}</span>
        </button>
      }
      drawn={isDrawn ? <PageDrawing source={asked === undefined && showing === "outline" ? "" : value} drawing={drawing} t={t} /> : undefined}
    />
  );
});

export function HtmlPre({ children }: { children?: ReactNode }) {
  const isWriting = useContext(MermaidStreamingContext) && !isClosedFence(children);
  const fence = readFence(children);
  if (!fence || !DRAWN_LANGUAGES.has(fence.language)) return <MarkdownPre>{children}</MarkdownPre>;
  return (
    <pre>
      <HtmlBlock {...fence} isWriting={isWriting} />
    </pre>
  );
}

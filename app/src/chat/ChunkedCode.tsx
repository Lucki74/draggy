import { memo, startTransition, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { SyntaxHighlighterProps } from "react-syntax-highlighter";
import createElement from "react-syntax-highlighter/dist/esm/create-element";
import { createViewWatcher, type ViewWatcher } from "./viewWatcher";

/** Long code, read by the highlighter in one go but given its coloured elements a chunk at a time.
 * Every chunk is on the page as text from the start, so find, selection and height do not change. */

export type HighlightedCode = Parameters<NonNullable<SyntaxHighlighterProps["renderer"]>>[0];
type CodeNode = HighlightedCode["rows"][number];

const CHUNK_LINES = 40;

/** How far outside the view a chunk gets its colours, in pixels. */
const COLOUR_AHEAD = 600;

function nodeText(node: CodeNode): string {
  return node.type === "text" ? String(node.value ?? "") : (node.children ?? []).map(nodeText).join("");
}

interface Chunk {
  nodes: CodeNode[];
  text: string;
}

/** The highlighter cuts its nodes at every line break, so a chunk can end after any of them. */
function chunksOf(nodes: CodeNode[]): Chunk[] {
  const chunks: Chunk[] = [];
  let start = 0;
  let lineCount = 0;
  let text = "";
  nodes.forEach((node, index) => {
    const part = nodeText(node);
    text += part;
    if (part.endsWith("\n")) lineCount += 1;
    if (lineCount < CHUNK_LINES && index < nodes.length - 1) return;
    chunks.push({ nodes: nodes.slice(start, index + 1), text });
    start = index + 1;
    lineCount = 0;
    text = "";
  });
  return chunks;
}

interface CodeChunkProps extends Pick<HighlightedCode, "stylesheet" | "useInlineStyles"> {
  chunk: Chunk;
  watcher: ViewWatcher;
  startsColoured: boolean;
}

const CodeChunk = memo(function CodeChunk({ chunk, watcher, startsColoured, stylesheet, useInlineStyles }: CodeChunkProps) {
  const ref = useRef<HTMLSpanElement>(null);
  // Without an observer nothing would ever colour the rest, so all of it starts coloured.
  const [isColoured, setIsColoured] = useState(() => startsColoured || typeof IntersectionObserver === "undefined");

  // The observer answers a frame late, which would flash plain text where code was coloured while it streamed.
  useLayoutEffect(() => {
    if (isColoured || !ref.current) return;
    const { top, bottom } = ref.current.getBoundingClientRect();
    if (bottom > 0 && top < window.innerHeight) setIsColoured(true);
  }, [isColoured]);

  useEffect(() => {
    if (isColoured || !ref.current) return;
    return watcher.watch(ref.current, {
      enter: (onScreen) => {
        if (onScreen) setIsColoured(true);
        else startTransition(() => setIsColoured(true));
      },
      // Coloured once, a chunk stays that way.
      leave: () => {},
      unmount: () => {},
    });
  }, [isColoured, watcher]);

  // An inline box: a block would add line breaks to copied text and give each chunk its own width.
  return (
    <span ref={ref} data-code-chunk={isColoured ? "coloured" : "plain"}>
      {isColoured
        ? chunk.nodes.map((node, index) => createElement({ node, stylesheet, useInlineStyles, key: index }))
        : chunk.text}
    </span>
  );
});

export default function ChunkedCode({ rows, stylesheet, useInlineStyles }: HighlightedCode) {
  const chunks = useMemo(() => chunksOf(rows), [rows]);
  const [watcher] = useState(() => createViewWatcher({ root: "[data-scroller]", margin: COLOUR_AHEAD }));

  return chunks.map((chunk, index) => (
    <CodeChunk
      key={index}
      chunk={chunk}
      watcher={watcher}
      // A chat opens scrolled to its end, after the first layout, so the last chunk is as likely in view as the first.
      startsColoured={index === 0 || index === chunks.length - 1}
      stylesheet={stylesheet}
      useInlineStyles={useInlineStyles}
    />
  ));
}

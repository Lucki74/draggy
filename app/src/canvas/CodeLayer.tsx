import { memo, useCallback, useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { flushSync } from "react-dom";
import { createViewWatcher, type ViewWatcher } from "../chat/viewWatcher";
import { segmentStyle } from "../diff/diffHighlight";
import { highlightLines, type Highlighter, type Segment } from "../diff/highlightLines";
import { logSwallow } from "../logger";
import { blockStarts, colourBlocks, editBlocks, hasOverlongLine, splitBlocks, type CodeBlock } from "./codeBlocks";
import { createColourReader, type ColourReader } from "./colourReader";

/** Up to this length the colours are read with the letter itself, so they are right in the same frame. */
export const SHORT_CODE_CHARS = 12_000;

/** How far outside the view lines get their colours and numbers, in pixels. */
const AHEAD = 600;

/** Keeps an empty line, or the one after a last line break, as high as the text field draws it. */
const EMPTY_LINE = "\u200b";

let loading: Promise<Highlighter> | null = null;

function loadHighlighter(): Promise<Highlighter> {
  loading ??= import("refractor/all").then((all) => all.refractor as unknown as Highlighter);
  return loading;
}

/** Letters the code font lacks come from other fonts, whose slanted and bold ones are wider than those in the field. */
const NOT_IN_CODE_FONT = /[^\0-\u024f]/;

function runStyle({ text, classes }: Segment): CSSProperties | undefined {
  const style = segmentStyle(classes);
  return style && NOT_IN_CODE_FONT.test(text) ? { ...style, fontStyle: "normal", fontWeight: "normal" } : style;
}

interface Shown {
  text: string;
  highlighter: Highlighter | null;
  blocks: CodeBlock[];
}

function show(before: Shown, text: string, highlighter: Highlighter | null, language: string | null): Shown {
  const blocks = editBlocks(before.blocks, text);
  if (!language) return { text, highlighter, blocks: blocks.map((block) => (block.colours ? { ...block, colours: null } : block)) };
  if (!highlighter || !highlighter.registered(language)) return { text, highlighter, blocks };
  const lines = highlightLines(highlighter, language, text.split("\n"));
  const starts = blockStarts(blocks);
  const colours = new Map(blocks.map(({ id, lineCount }, index) => [id, lines.slice(starts[index], starts[index] + lineCount)]));
  return { text, highlighter, blocks: colourBlocks(blocks, blocks, colours) };
}

/** The text in blocks with their colours, and a callback for blocks that come into view or leave it. */
function useCodeBlocks(text: string, language: string | null) {
  const isShort = text.length <= SHORT_CODE_CHARS;
  const [loaded, setLoaded] = useState<Highlighter | null>(null);
  const highlighter = isShort ? loaded : null;
  const [before, setShown] = useState<Shown>(() => ({ text, highlighter: null, blocks: splitBlocks(text) }));
  const shown = before.text === text && before.highlighter === highlighter ? before : show(before, text, highlighter, language);
  if (shown !== before) setShown(shown);

  useEffect(() => {
    if (!isShort || !language || loaded) return;
    let live = true;
    loadHighlighter().then(
      (ready) => live && setLoaded(() => ready),
      (error: unknown) => logSwallow("canvas", error, "the code stays uncoloured"),
    );
    return () => {
      live = false;
    };
  }, [isShort, language, loaded]);

  const latest = useRef(shown);
  const reader = useRef<ColourReader | null>(null);
  const [inView] = useState(() => new Set<number>());

  const readColours = useCallback(() => {
    const { text: now, blocks } = latest.current;
    if (!language || now.length <= SHORT_CODE_CHARS) return;
    reader.current ??= createColourReader(language, (read, colours) =>
      setShown((current) =>
        current.text.length <= SHORT_CODE_CHARS ? current : { ...current, blocks: colourBlocks(current.blocks, read, colours) },
      ),
    );
    reader.current.read({ text: now, blocks, inView });
  }, [language, inView]);

  useLayoutEffect(() => {
    latest.current = shown;
    readColours();
  }, [shown, readColours]);

  // Before the layout effect of a new language, which would otherwise have its own worker closed here.
  useLayoutEffect(
    () => () => {
      reader.current?.close();
      reader.current = null;
    },
    [language],
  );

  const onView = useCallback(
    (id: number, isInView: boolean) => {
      if (!isInView) inView.delete(id);
      else {
        inView.add(id);
        readColours();
      }
    },
    [inView, readColours],
  );
  return { blocks: shown.blocks, onView };
}

/** One line. A letter draws only its own line again, since the runs of the others stay the same objects. */
const CodeLine = memo(function CodeLine({ number, text, runs }: { number: number; text: string; runs: Segment[] | null }) {
  return (
    <div className="relative">
      <span data-line-number className="visible absolute end-full me-[21px] whitespace-nowrap font-mono text-[var(--line-number)]">
        {number}
      </span>
      {runs && text
        ? runs.map((run, index) => (
            <span key={index} style={runStyle(run)}>
              {run.text}
            </span>
          ))
        : text || EMPTY_LINE}
    </div>
  );
});

interface BlockLinesProps {
  block: CodeBlock;
  firstLine: number;
  watcher: ViewWatcher;
  onView: (id: number, isInView: boolean) => void;
}

const BlockLines = memo(function BlockLines({ block, firstLine, watcher, onView }: BlockLinesProps) {
  const { id, text, colours } = block;
  const ref = useRef<HTMLDivElement>(null);
  const [isInView, setIsInView] = useState(typeof IntersectionObserver === "undefined");

  // The observer answers a frame late, which would show the first lines without their numbers.
  useLayoutEffect(() => {
    const node = ref.current;
    if (!node) return;
    const { top, bottom } = node.getBoundingClientRect();
    if (isInView || (bottom > 0 && top < window.innerHeight)) {
      setIsInView(true);
      onView(id, true);
    }
    if (typeof IntersectionObserver === "undefined") return () => onView(id, false);
    const move = (next: boolean) => {
      setIsInView(next);
      onView(id, next);
    };
    // Drawn at once, or a jump through the file shows a frame without line numbers.
    const stop = watcher.watch(node, { enter: () => flushSync(() => move(true)), leave: () => move(false), unmount: () => {} });
    return () => {
      stop();
      onView(id, false);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `isInView` only counts when the block appears
  }, [id, watcher, onView]);

  if (!isInView) return <div ref={ref}>{!text || text.endsWith("\n") ? text + EMPTY_LINE : text}</div>;
  return (
    <div ref={ref}>
      {text.split("\n").map((line, index) => (
        <CodeLine key={index} number={firstLine + index + 1} text={line} runs={colours && colours[index]} />
      ))}
    </div>
  );
});

/** The text behind the code editor's field, in the same places, with its colours and line numbers. Every line is
 * there as text, and only the lines near the view have elements of their own. */
export default function CodeLayer({ text, language }: { text: string; language: string | null }) {
  const { blocks, onView } = useCodeBlocks(text, hasOverlongLine(text) ? null : language);
  const [watcher] = useState(() => createViewWatcher({ root: "[data-code-scroller]", margin: AHEAD }));
  const starts = blockStarts(blocks);
  return blocks.map((block, index) => (
    <BlockLines key={block.id} block={block} firstLine={starts[index]} watcher={watcher} onView={onView} />
  ));
}

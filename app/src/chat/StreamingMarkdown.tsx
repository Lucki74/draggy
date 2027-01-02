import { createContext, Fragment, memo, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { MermaidStreamingContext } from "./mermaidStreaming";
import ReactMarkdown from "react-markdown";
import type { Components } from "react-markdown";
import { OpenCodeFence } from "./CodeBlock";
import { DRAWN_LANGUAGES, fenceLanguage } from "./codeFence";
import { HtmlBlock } from "./HtmlBlock";
import { PLAIN_COMPONENTS, REHYPE_PLUGINS, REPLY_REMARK_PLUGINS, UNFINISHED_REMARK_PLUGINS } from "./markdown";
import { closeOpenMarks } from "./openMarks";
import { advanceReveal, blockStarts, nextWordEnd, readFenceBlock, readOpenFence, rehypeCaret, rehypeClosedFences, rehypeWordFade, sharedPrefix } from "./streamReveal";

/** A stream quiet for this long has its last line shown, rather than held back waiting for the rest. */
const QUIET_MS = 400;

/** Every update parses the block being written again. One longer than this is shown in steps. */
const LONG_BLOCK_CHARS = 20_000;

/** The wait between two steps of a long block: longer as it grows, so parsing it never fills the whole time. */
const stepMs = (chars: number) => Math.min(2000, chars / 500);

/** The least time between two renders of the block being written. The word fade hides the steps. */
const RENDER_GAP_MS = 50;

/** A render that held up a frame is followed by this many times as long without one, so typing stays free. */
const REST_FACTOR = 3;

/** A wait shorter than this is spent on frames, since a timer could overshoot it. */
const SLEEP_MIN_MS = 20;

/** A frame later than this comes from a hidden window, not from a render. */
const LATE_MAX_MS = 300;

/** A longer block stops fading word by word: thousands of extra elements cost more than the fade adds. */
const FADE_MAX_CHARS = 3000;

const prefersLessMotion = () =>
  typeof window !== "undefined" && Boolean(window.matchMedia?.("(prefers-reduced-motion: reduce)").matches);

interface Shown {
  source: string;
  /** How far the reveal has got. */
  position: number;
}

interface Blocks {
  source: string;
  starts: number[];
}

interface Timing extends Shown {
  budget: number;
  /** The position last given to React, and when. */
  rendered: number;
  renderedAt: number;
  justRendered: boolean;
  gap: number;
}

interface StreamingMarkdownProps {
  source: string;
  /** More text is still coming. */
  streaming: boolean;
  /** Whether text already there when this mounts is revealed too, or shown as it is. */
  animateOnMount: boolean;
  /** All of the text is there at once, also what the reveal had not reached yet. */
  whole?: boolean;
  components?: Components;
  /** A page in the text is a drawing from its first letter on. */
  drawsPages?: boolean;
}

/** How much of the reply was on screen before the latest render. */
const SeenContext = createContext<RefObject<number>>({ current: 0 });

/** One word. It fades in unless it was on screen before: text after it can move it into a new
 * element, as when a list gets space between its items or a line becomes a table's header. */
function StreamWord({ at, children }: { at: number; children?: ReactNode }) {
  const seen = useContext(SeenContext);
  const [fades] = useState(() => at >= seen.current);
  return fades ? <span className="stream-word">{children}</span> : children;
}

/** One top-level block. A finished one renders once; only the one being written renders again. */
const MarkdownBlock = memo(function MarkdownBlock({
  source,
  start,
  unfinished,
  caret,
  fade,
  components,
}: {
  source: string;
  /** Where the block starts in the reply. */
  start: number;
  /** More of this block is still to be shown. */
  unfinished: boolean;
  /** The block being written, which carries the ember caret. */
  caret: boolean;
  /** Words fade in as they are added. Set for the last blocks only, to keep the tree small. */
  fade: boolean;
  components?: Components;
}) {
  // The caret goes in first, so it lands after the last word rather than inside it.
  const rehypePlugins = useMemo(
    () => [
      ...(REHYPE_PLUGINS as unknown[]),
      ...(unfinished ? [rehypeClosedFences] : []),
      ...(caret ? [rehypeCaret] : []),
      ...(fade ? [[rehypeWordFade, { start }]] : []),
    ],
    [unfinished, caret, fade, start],
  );

  return (
    <ReactMarkdown
      remarkPlugins={unfinished ? UNFINISHED_REMARK_PLUGINS : REPLY_REMARK_PLUGINS}
      rehypePlugins={rehypePlugins as never}
      components={components}
    >
      {unfinished ? closeOpenMarks(source) : source}
    </ReactMarkdown>
  );
});

/** A page in a fence of its own. It stays the same block from its first letter on, so the drawing is not made a second
 * time when the fence closes, and nothing in it is read as Markdown. */
function readPageBlock(block: string) {
  const fence = readFenceBlock(block);
  if (!fence) return null;
  const language = fenceLanguage(`language-${fence.language}`);
  return DRAWN_LANGUAGES.has(language) ? { language, value: fence.code.replace(/\n$/, ""), isOpen: fence.isOpen } : null;
}

const FENCE = /^(?:```|~~~)/;
const CARET = <span className="ember-caret" aria-hidden="true" />;

/** Markdown that arrives in bursts. The reveal follows the pace, and only the block still being
 * written is rendered again. */
export default function StreamingMarkdown({
  source: latest,
  streaming,
  animateOnMount,
  whole = false,
  components: given = PLAIN_COMPONENTS,
  drawsPages = false,
}: StreamingMarkdownProps) {
  const components = useMemo(() => ({ ...given, "stream-word": StreamWord }), [given]);
  const [parsed, setParsed] = useState<Blocks>(() => ({ source: latest, starts: blockStarts(latest) }));
  const tailStart = parsed.starts.at(-1) ?? 0;
  const tail = latest.length - tailStart;
  // Code still being written is not parsed as Markdown, so it needs no steps.
  const long = tail > LONG_BLOCK_CHARS && !readOpenFence(latest.slice(tailStart));
  const stepped = long && streaming;
  const source = stepped ? parsed.source : latest;

  const waiting = useRef({ latest, tail });
  useEffect(() => {
    waiting.current = { latest, tail };
  }, [latest, tail]);

  useEffect(() => {
    if (!stepped) return;
    let timer = 0;
    const wait = () => {
      timer = window.setTimeout(() => {
        const next = waiting.current.latest;
        setParsed((last) => (last.source === next ? last : { source: next, starts: blockStarts(next, last) }));
        wait();
      }, stepMs(waiting.current.tail));
    };
    wait();
    return () => clearTimeout(timer);
  }, [stepped]);

  const [shown, setShown] = useState<Shown>(() => {
    const start = animateOnMount && !prefersLessMotion() ? 0 : source.length;
    return { source, position: start };
  });

  // A stream rewritten rather than extended starts again from where the two versions agree.
  let view = shown;
  if (shown.source !== source) {
    const agreed = Math.min(shown.position, sharedPrefix(shown.source, source));
    view = { source, position: agreed };
    setShown(view);
  }
  if (whole && view.position < source.length) {
    view = { source, position: source.length };
    setShown(view);
  }

  // Fading is for text that arrives live, not for a reply shown as it is.
  const [animate, setAnimate] = useState(() => !prefersLessMotion() && (animateOnMount || streaming));
  if (streaming && !animate && !prefersLessMotion()) setAnimate(true);

  // Parsed again from the last blocks only: the ones before them cannot change any more.
  let blocks = parsed;
  if (parsed.source !== source) {
    blocks = { source, starts: blockStarts(source, parsed) };
    setParsed(blocks);
  }

  const timingRef = useRef<Timing | null>(null);

  const streamingRef = useRef(streaming);
  useEffect(() => {
    streamingRef.current = streaming;
  }, [streaming]);

  useEffect(() => {
    if (whole) {
      timingRef.current = null;
      return;
    }
    if (timingRef.current === null) {
      timingRef.current = {
        ...view,
        budget: 0,
        rendered: view.position,
        renderedAt: -Infinity,
        justRendered: false,
        gap: RENDER_GAP_MS,
      };
    }
    const timing = timingRef.current;

    if (timing.source !== source) {
      const agreed = Math.min(timing.position, sharedPrefix(timing.source, source));
      timing.source = source;
      timing.position = agreed;
      timing.rendered = Math.min(timing.rendered, agreed);
    }

    let frame = 0;
    let sleep: ReturnType<typeof setTimeout> | undefined;
    let slept = 0;
    let last = performance.now();
    const changedAt = last;

    const wakeAfter = (wait: number) => {
      sleep = setTimeout(() => (frame = requestAnimationFrame(tick)), wait);
    };

    const tick = (now: number) => {
      const elapsed = Math.min(Math.max(64, slept), now - last);
      slept = 0;
      // The frame right after a render is late by what the render cost.
      if (timing.justRendered) timing.gap = Math.max(RENDER_GAP_MS, Math.min(now - last, LATE_MAX_MS) * REST_FACTOR);
      timing.justRendered = false;
      last = now;

      const flowing = streamingRef.current && now - changedAt < QUIET_MS;
      // A long block is on screen already, so the reveal keeps up with it and the next block starts from there.
      const next = long ? { position: source.length, budget: 0 } : advanceReveal(source, timing, elapsed, flowing);
      timing.position = next.position;
      timing.budget = next.budget;

      if (timing.position !== timing.rendered && now - timing.renderedAt >= timing.gap) {
        setShown({ source, position: timing.position });
        timing.rendered = timing.position;
        timing.renderedAt = now;
        timing.justRendered = true;
      }

      if (timing.justRendered) {
        frame = requestAnimationFrame(tick);
      } else if (timing.position !== timing.rendered || nextWordEnd(source, timing.position, flowing) > timing.position) {
        // Nothing is shown before the gap is over, so the frames until then are left alone.
        const wait = timing.renderedAt + timing.gap - now;
        if (wait < SLEEP_MIN_MS) frame = requestAnimationFrame(tick);
        else {
          slept = wait + 64;
          wakeAfter(wait);
        }
      } else if (flowing && timing.position < source.length) {
        // Only half a word is left. It is shown once the stream has been quiet for a while.
        wakeAfter(QUIET_MS - (now - changedAt));
      }
    };

    frame = requestAnimationFrame(tick);
    return () => {
      cancelAnimationFrame(frame);
      clearTimeout(sleep);
    };
    // The clock restarts for each new text; how far the reveal got lives on in timingRef.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [source, streaming, whole]);

  const end = long ? source.length : view.position;
  const seen = useRef(0);
  useLayoutEffect(() => {
    seen.current = end;
  }, [end]);

  const parts: { start: number; end: number }[] = [];
  for (let index = 0; index < blocks.starts.length && blocks.starts[index] < end; index++) {
    parts.push({
      start: blocks.starts[index],
      end: Math.min(blocks.starts[index + 1] ?? end, end),
    });
  }

  const growing = streaming || end < source.length;

  return (
    <SeenContext.Provider value={seen}>
      {parts.map((part, index) => {
        const isLast = index === parts.length - 1;
        const block = source.slice(part.start, part.end);
        const page = drawsPages ? readPageBlock(block) : null;
        if (page) {
          return (
            <Fragment key={part.start}>
              <pre>
                <HtmlBlock language={page.language} value={page.value} isWriting={isLast && growing && page.isOpen} />
              </pre>
              {streaming && isLast ? CARET : null}
            </Fragment>
          );
        }
        const open = isLast && growing ? readOpenFence(block) : null;
        // A diagram waits for its whole source.
        const fence = open && !open.language.startsWith("mermaid") ? open : null;
        // A fence that has closed is whole, whatever comes after it.
        const isOpen = isLast && growing && (open !== null || !FENCE.test(block));
        return (
          <MermaidStreamingContext.Provider key={part.start} value={isOpen}>
            {fence ? (
              <>
                <OpenCodeFence {...fence} />
                {streaming ? CARET : null}
              </>
            ) : (
              <MarkdownBlock
                source={block}
                start={part.start}
                unfinished={growing && isLast}
                caret={streaming && isLast}
                fade={animate && index >= parts.length - 2 && block.length <= FADE_MAX_CHARS}
                components={components}
              />
            )}
          </MermaidStreamingContext.Provider>
        );
      })}
    </SeenContext.Provider>
  );
}

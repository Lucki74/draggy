import { useCallback, useEffect, useRef, useState } from "react";
import { HEADER_BUTTON } from "../CodeBlock";
import type { HtmlDrawing } from "../htmlDrawing";
import { restoreToComposer } from "../mentions";
import { DraftFrame, type DraftHandle } from "./DraftFrame";
import { DrawingBox } from "./DrawingBox";
import type { Trouble } from "./frameMessages";
import { FILLING_PX, capHeight, placeInChat, rememberPlace } from "./heights";
import { createLabelLine, type LabelLine } from "./labels";
import { LiveFrame, type NoScripts } from "./LiveFrame";
import { useDrawingScripts } from "./scripts";
import { createSpring, type Spring } from "./spring";
import { StillFrame } from "./StillFrame";

/** A game or a form is not cut as early as a picture. */
const MAX_STILL_HEIGHT = 480;
const MAX_LIVE_HEIGHT = 640;
/** The show at the end is over by then. The page can be used from its first moment. */
const FINISH_MS = 700;
const FADE = "transition-opacity duration-[160ms] ease-linear motion-reduce:transition-none";

/** `writing`: the draft shows what there is. `finishing`: the finished page is made behind it. `leaving`: the page shows,
 * and what belonged to the writing fades. */
type Phase = "writing" | "finishing" | "leaving" | "done";

/** Its script reads how tall the window is, so what the draft shows says nothing about the height of the page. */
const READS_WINDOW = /\binnerHeight\b|\bdocumentElement\.clientHeight\b/;

const prefersLessMotion = () => Boolean(window.matchMedia?.("(prefers-reduced-motion: reduce)").matches);

interface PageDrawingProps {
  source: string;
  /** Null while the page is written. */
  drawing: HtmlDrawing | null;
  t: (key: string) => string;
}

/** A page of a reply as a drawing, from its first letter on. */
export function PageDrawing({ source, drawing, t }: PageDrawingProps) {
  const runs = useDrawingScripts();
  const [isStill] = useState(prefersLessMotion);
  const [phase, setPhase] = useState<Phase>(drawing ? "done" : "writing");
  const [arrives] = useState(!drawing);
  // A stopped reply that goes on keeps its drawing until the new one is whole.
  const [final, setFinal] = useState(drawing && { source, drawing });
  if (drawing && final?.source !== source) setFinal({ source, drawing });
  if (drawing && phase === "writing") setPhase("finishing");

  // What the finished page has told, or 0.
  const [height, setHeight] = useState(() => placeInChat(source).height);
  // Whoever saw it being written has all of it.
  const [isWhole, setIsWhole] = useState(() => arrives || placeInChat(source).isWhole);
  const [label, setLabel] = useState("htmlMakesStart");
  // What went wrong belongs to one version of the page. The next one starts afresh.
  const [problem, setProblem] = useState<{ source: string; failure?: NoScripts; trouble?: Trouble }>();
  const { failure, trouble } = problem && problem.source === final?.source ? problem : {};
  const box = useRef<HTMLDivElement>(null);
  const draft = useRef<DraftHandle>(null);
  // The sliders of a scene move it in the page only.
  const isLive = Boolean(final?.drawing.hasScripts || final?.drawing.hasScene) && runs && !failure;
  const isArriving = phase !== "done";
  const isShown = phase === "leaving" || phase === "done";

  const growth = useRef<{ spring: Spring; line: LabelLine }>(undefined);
  useEffect(() => {
    if (!arrives) return;
    const spring = createSpring((next) => {
      if (box.current) box.current.style.height = `${next.toFixed(1)}px`;
    });
    const line = createLabelLine(setLabel);
    spring.jump(0);
    growth.current = { spring, line };
    return () => {
      spring.end();
      line.end();
    };
  }, [arrives]);

  const [drafted, setDrafted] = useState(0);
  const [draftWindow, setDraftWindow] = useState(0);
  // The place of the draft is kept until the page has told its own height. A page as tall as its window gets the one it
  // was drafted in, so it stays as tall as it was.
  const tall = height || drafted;
  // It only grows, so the text below never moves up again.
  const grow = useCallback((asked: number, window: number) => {
    setDrafted((last) => Math.max(last, capHeight(asked)));
    setDraftWindow(capHeight(window));
  }, []);

  const pageSource = final?.source ?? source;
  // The same each time the page is laid out, or one sized by its window would grow whenever the user scrolls back to it.
  const firstWindow = placeInChat(pageSource).window || (READS_WINDOW.test(pageSource) ? 0 : draftWindow) || FILLING_PX;
  const onHeight = useCallback(
    (asked: number) => {
      const next = capHeight(asked);
      if (!next) return;
      rememberPlace(pageSource, { height: next, isWhole, window: firstWindow });
      setHeight(next);
    },
    [pageSource, isWhole, firstWindow],
  );
  const onWhole = (next: boolean) => {
    rememberPlace(pageSource, { isWhole: next });
    setIsWhole(next);
  };
  useEffect(() => {
    const spring = growth.current?.spring;
    // From here on the box has the height of its page.
    if (phase === "done") return spring?.end();
    const isEnd = phase === "leaving";
    if (isStill) spring?.jump(isEnd ? tall : drafted);
    else spring?.to(isEnd ? tall : drafted, isEnd);
  }, [phase, tall, drafted, isStill]);

  const finish = useCallback(() => setPhase((last) => (last === "leaving" ? "done" : last)), []);
  useEffect(() => {
    if (phase !== "leaving") return;
    const timer = setTimeout(finish, isStill ? 0 : FINISH_MS);
    return () => clearTimeout(timer);
  }, [phase, isStill, finish]);

  const holdScenes = useCallback(async () => (await draft.current?.holdScenes()) ?? [], []);
  const [hasLeft, setHasLeft] = useState(false);
  const onLeft = useCallback(() => setHasLeft(true), []);
  const isClear = hasLeft || phase === "done";
  const onShown = useCallback(() => setPhase((last) => (last === "finishing" ? "leaving" : last)), []);
  const say = useCallback(
    (next: string) => {
      // Without its scripts nothing is made to work.
      if (runs || next !== "htmlMakesWork") growth.current?.line.say(next);
    },
    [runs],
  );

  // Ahead of what is being typed. The error is the page's own text, which replace() must not read as a pattern.
  const fix = () => restoreToComposer(t("htmlFixRequest").replace("{error}", () => (trouble?.isSlow ? t("htmlTooSlow") : (trouble?.text ?? ""))));
  const note = trouble ? (
    <>
      {t(trouble.isSlow ? "htmlTooSlow" : "htmlTrouble")}
      <button type="button" onClick={fix} className={HEADER_BUTTON}>
        {t("htmlFixIt")}
      </button>
    </>
  ) : final?.drawing.hasScripts && !isLive ? (
    t(failure ?? "htmlScriptsOff")
  ) : null;

  return (
    // Pulling the pointer over a drawing that arrives would mark the chat around it.
    <div data-arriving={isArriving ? "" : undefined} onMouseDown={isArriving ? (event) => event.preventDefault() : undefined} className={`relative ${isArriving ? "select-none" : ""}`}>
      {isArriving ? (
        <>
          <div aria-hidden="true" className={`pointer-events-none absolute -inset-x-[18px] -top-5 -bottom-[18px] rounded-2xl border border-rule transition-opacity duration-[420ms] delay-[160ms] ease-linear motion-reduce:transition-none ${isShown ? "opacity-0" : ""}`} />
          <div role="status" className={`absolute -top-[30px] -start-2 z-10 h-5 rounded-xs bg-surface-canvas px-2 font-sans text-[0.8125rem] leading-5 text-text-secondary ${FADE} ${isShown ? "opacity-0" : ""}`}>
            <span key={label} className="block animate-[fade-in_200ms_linear] motion-reduce:animate-none">{t(label)}…</span>
          </div>
        </>
      ) : null}
      <DrawingBox height={tall} limit={isLive ? MAX_LIVE_HEIGHT : MAX_STILL_HEIGHT} isWhole={isWhole} onWhole={onWhole} isArriving={isArriving} box={box} note={note} t={t}>
        {!final ? null : isLive ? (
          <LiveFrame
            key={final.source}
            source={final.source}
            arrival={arrives ? { isStill } : undefined}
            isStill={isStill}
            height={tall}
            firstWindow={firstWindow}
            isHidden={!isShown}
            isClear={isClear}
            onHeight={onHeight}
            holdScenes={holdScenes}
            onShown={onShown}
            onTouched={finish}
            onTrouble={(next) => setProblem({ source: final.source, trouble: next })}
            onFail={(reason) => setProblem({ source: final.source, failure: reason })}
            t={t}
          />
        ) : (
          <StillFrame key={final.source} source={final.source} drawing={final.drawing} isStill={isStill} height={tall} isHidden={!isShown} isClear={isClear} onHeight={onHeight} holdScenes={holdScenes} onShown={onShown} t={t} />
        )}
        {isArriving ? (
          <DraftFrame ref={draft} source={source} isWriting={!drawing} isLeaving={isShown} hasLeft={hasLeft} onLeft={onLeft} isStill={isStill} height={drafted} onHeight={grow} onLabel={say} />
        ) : null}
      </DrawingBox>
    </div>
  );
}

import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import { EFFORT_ORDER } from "../ai/effort";
import type { EffortLevel } from "../types";
import { Icon } from "../ui";
import { isTab } from "../ui/shortcuts";
import { HEAD_COLS, SIDE } from "./effortActs";
import { createFigure } from "./effortFigures";
import { prefersStill } from "./effortMotion";
import { cellSize, toPixel } from "./effortPixels";
import { AUTO } from "./effortStory";
import { pixelTheme } from "./effortTheme";
import { autoLevel, levelAt, placeOf, useDrag, useEffortLevel, type EffortControlProps } from "./useEffortLevel";

const WORDS: readonly EffortLevel[] = ["auto", ...EFFORT_ORDER];

/** Every level's name in one place, so the control keeps its width when the level changes. */
function LevelWord({ level, sent, name }: { level: EffortLevel; sent: EffortLevel; name: (level: EffortLevel) => string }) {
    return (
        <span className="effort-word" aria-hidden="true">
            {WORDS.map((one) => (
                <span key={one} data-on={one === level || undefined} data-off={one === "off" || undefined}>
                    {name(one)}
                    {one === level && sent !== level && <span className="effort-sent"> → {name(sent)}</span>}
                </span>
            ))}
        </span>
    );
}

/** Puts the figure's cells on the grid of the box, so that both are one picture. */
function useGrid(ref: RefObject<HTMLElement | null>) {
    useLayoutEffect(() => {
        const el = ref.current!;
        const box = el.closest("form")?.querySelector<HTMLElement>("[data-testid=effort-backdrop]");
        if (!box) return;
        const snap = () => {
            el.style.translate = "";
            const [a, b] = [el.getBoundingClientRect(), box.getBoundingClientRect()];
            const scale = b.width / box.offsetWidth || 1;
            const cell = cellSize();
            const off = (at: number, from: number) => Math.round((at - from) / scale / cell) * cell - (at - from - toPixel(from)) / scale;
            el.style.translate = `${off(a.left, b.left)}px ${off(a.bottom, b.top)}px`;
        };
        snap();
        const watch = new ResizeObserver(snap);
        watch.observe(box);
        watch.observe(el.closest("[data-testid=effort-gauge]") ?? el);
        return () => watch.disconnect();
    }, [ref]);
}

/** The small figure of a place, and the picture it is drawn in. */
function useFigure(place: number, lit = true) {
    const picture = useRef<HTMLImageElement>(null);
    const figure = useRef<ReturnType<typeof createFigure> | null>(null);
    const start = useRef({ place, lit });

    useLayoutEffect(() => {
        const el = picture.current!;
        const drawn = createFigure(el, () => pixelTheme(el), start.current.place, start.current.lit);
        drawn.paint();
        figure.current = drawn;
        // The accent and light or dark are attributes further up.
        const watch = new MutationObserver(() => drawn.paint());
        for (const root of [document.documentElement, document.body]) watch.observe(root, { attributes: true, attributeFilter: ["class", "style", "data-theme"] });
        window.addEventListener("resize", drawn.paint);
        return () => {
            watch.disconnect();
            window.removeEventListener("resize", drawn.paint);
            drawn.destroy();
        };
    }, []);
    useLayoutEffect(() => {
        start.current = { place, lit };
        figure.current!.light(lit);
    }, [place, lit]);

    return { figure, drawing: <img ref={picture} alt="" decoding="sync" draggable={false} style={{ left: -SIDE * cellSize() }} /> };
}

/** The figure in the control. It hops to a new level, and shows what it can do once selector and scene are out of the way.
 * `turn` counts how often the same level was picked again. */
function Figure({ place: level, turn, open, calm, busy }: { place: number; turn: number; open: boolean; calm: boolean; busy: boolean }) {
    const place = useRef<HTMLSpanElement>(null);
    const { figure, drawing } = useFigure(level);
    const before = useRef({ level, turn });
    useGrid(place);

    useLayoutEffect(() => {
        if (before.current.level === level && before.current.turn === turn) return;
        before.current = { level, turn };
        const still = busy || prefersStill();
        figure.current!.show(level, !still && !open);
        if (!still) figure.current!.act();
        // open and busy are read at the moment of the change only.
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [level, turn]);
    useLayoutEffect(() => figure.current!.calm(open || calm || busy), [figure, open, calm, busy]);
    useEffect(() => figure.current!.busy(busy && !prefersStill()), [figure, busy]);

    return <span ref={place} className="effort-figure" style={{ width: HEAD_COLS * cellSize() }} data-effort-origin="" data-effort-bare="">{drawing}</span>;
}

/** Five cells: how many levels there are, and which one is on.
 * Auto marks the level it is `known` to come to, or all of them as open to the model. */
function Pips({ index, known, top }: { index: number; known: number | null; top: number }) {
    return (
        <span className="effort-pips" data-open={(index === AUTO && known === null) || undefined} aria-hidden="true">
            {EFFORT_ORDER.map((one, i) => <i key={one} data-on={i === index || undefined} data-known={(index === AUTO && i === known) || undefined} data-locked={i > top || undefined} />)}
        </span>
    );
}

function Note({ children }: { children: ReactNode }) {
    return (
        <div role="status" className="absolute bottom-full start-0 z-30 mb-2 w-56 rounded-sm border border-rule bg-surface-base px-2.5 py-2 text-[0.75rem] leading-5 text-text-secondary shadow-elev-1 float-in">
            {children}
        </div>
    );
}

/** Says a level that changed from elsewhere, by shortcut or /think. The slider says its own value while it has the focus. */
function LevelNews({ level, disabled, t }: { level: string; disabled: boolean; t: (key: string) => string }) {
    const ref = useRef<HTMLParagraphElement>(null);
    const said = useRef(level);
    useEffect(() => {
        if (said.current === level) return;
        said.current = level;
        if (!disabled && !ref.current!.parentElement!.contains(document.activeElement)) ref.current!.textContent = t("effortLive").replace("{level}", level);
    }, [level, disabled, t]);
    return <p ref={ref} aria-live="polite" className="sr-only" />;
}

/** Cells from one figure in the open selector to the next, where there is room. */
const APART = 28;
/** What is round all six: padding and border, px. */
const ROUND = 14;

/** One figure in the open selector with its name.
 * `seen`: the pointer or a key has just come to it, so it shows what it can do. */
function Choice({ place, on, seen, locked, title, children }: { place: number; on: boolean; seen: boolean; locked: boolean; title?: string; children: ReactNode }) {
    const { figure, drawing } = useFigure(place, on);
    useLayoutEffect(() => {
        if (seen && !prefersStill()) figure.current!.act();
        figure.current!.calm(!seen);
    }, [figure, seen]);
    return (
        <span className="effort-choice" data-on={on || undefined} title={title}>
            <span className="effort-figure" style={{ width: HEAD_COLS * cellSize() }}>{drawing}</span>
            {locked && <Icon name="lock-simple" size={12} />}
            <span>{children}</span>
        </span>
    );
}

/** The figure of the level, which is the robot dragon on Auto, and the level's name.
 * A press opens all of them, and the same press can slide along them. */
export function EffortPixelControl(props: EffortControlProps) {
    const { t, sent, tight } = props;
    const effort = useEffortLevel(props);
    const { top, disabled, name, shown } = effort;
    const root = useRef<HTMLDivElement>(null);
    const panel = useRef<HTMLDivElement>(null);
    const [open, setOpen] = useState<{ start: number; width: number } | null>(null);
    /** The place under the pointer, or "key" when a key has moved the level. */
    const [over, setOver] = useState<number | "key" | null>(null);
    const [turn, setTurn] = useState(0);
    const wasOpen = useRef(false);
    const isOpen = open !== null;
    const { onMenu } = props;
    useEffect(() => {
        if (!isOpen) return;
        onMenu?.(true);
        return () => onMenu?.(false);
    }, [isOpen, onMenu]);

    const close = () => {
        setOpen(null);
        setOver(null);
    };
    useEffect(() => {
        if (open === null) return;
        const away = (event: PointerEvent) => { if (!root.current?.contains(event.target as Node)) close(); };
        const key = (event: globalThis.KeyboardEvent) => {
            if (event.key !== "Escape") return;
            event.stopPropagation();
            close();
        };
        document.addEventListener("pointerdown", away, true);
        document.addEventListener("keydown", key, true);
        return () => {
            document.removeEventListener("pointerdown", away, true);
            document.removeEventListener("keydown", key, true);
        };
    }, [open]);

    /** The place whose figure is nearest, also a little above and below the row. */
    const under = (event: { clientX: number; clientY: number }): number | null => {
        const box = panel.current?.getBoundingClientRect();
        if (!box || event.clientY > box.bottom + 4 || event.clientY < box.top - 40) return null;
        const far = [...panel.current!.children].map((one) => {
            const { left, width } = one.getBoundingClientRect();
            return Math.abs(left + width / 2 - event.clientX);
        });
        return AUTO + far.indexOf(Math.min(...far));
    };
    const down = useDrag({
        onStart: (event, target) => {
            if (disabled) return;
            wasOpen.current = open !== null;
            if (target === panel.current) return setOver(under(event));
            // Always at the same place, so a level is always found where it was.
            const box = root.current!.getBoundingClientRect();
            const scale = box.width / root.current!.offsetWidth || 1;
            const form = root.current!.closest("form")!.getBoundingClientRect();
            const before = (getComputedStyle(root.current!).direction === "rtl" ? form.right - box.right : box.left - form.left) / scale;
            const room = form.width / scale;
            const cell = cellSize();
            // An even number of cells, so that every figure stands on a whole pixel.
            const width = WORDS.length * Math.min(APART, 2 * Math.floor((room - ROUND) / WORDS.length / cell / 2)) * cell + ROUND;
            setOpen({ start: Math.max(Math.min(6, (room - width) / 2) - before, Math.min(-4, room - before - width - 8)), width });
        },
        onMove: (event) => { if (!disabled) setOver(under(event)); },
        onEnd: (event, cancelled) => {
            if (disabled) return;
            const at = cancelled ? null : under(event);
            if (at !== null) {
                effort.pick(levelAt(at));
                if (wasOpen.current && levelAt(at) === props.value) {
                    setTurn(turn + 1);
                    props.onAgain?.();
                }
                close();
            } else if (cancelled || wasOpen.current || over !== null) close();
        },
    });
    const onKeyDown = (event: KeyboardEvent) => {
        // The keys have already taken the level, so these only put the open selector away.
        if (open !== null && (["Enter", " "].includes(event.key) || isTab(event))) {
            if (!isTab(event)) event.preventDefault();
            return close();
        }
        effort.slider.onKeyDown(event);
        if (open !== null && event.defaultPrevented) setOver("key");
    };
    const at = over === "key" ? placeOf(shown) : over;
    const { toolsWords } = effort;
    return (
        <div ref={root} className="relative flex items-center">
            <div {...effort.slider} onKeyDown={onKeyDown} onPointerDown={down} onClick={disabled ? effort.ask : undefined} className="effort-control" data-tight={tight || undefined} data-disabled={disabled || undefined} data-ask={effort.canAsk || undefined} data-open={open !== null || undefined}>
                <Figure place={placeOf(shown)} turn={turn} open={isOpen} calm={Boolean(props.calm)} busy={Boolean(props.busy)} />
                <span className="effort-side" data-effort-bare="">
                    <LevelWord level={shown} sent={disabled ? "off" : sent} name={name} />
                    <Pips index={placeOf(shown)} known={autoLevel(props)} top={top} />
                </span>
            </div>
            {open !== null && (
                <div
                    ref={panel}
                    className="effort-lineup"
                    aria-hidden="true"
                    style={{ insetInlineStart: open.start, width: open.width }}
                    onPointerDown={down}
                    onPointerMove={(event) => { if (!event.buttons) setOver(under(event)); }}
                    onPointerLeave={(event) => { if (!event.buttons) setOver(null); }}
                >
                    {WORDS.map((level) => {
                        const place = placeOf(level);
                        return <Choice key={level} place={place} on={place === (at ?? placeOf(shown))} seen={place === at && !props.busy} locked={place > top} title={level === "auto" ? t("effortAutoHint") : undefined}>{name(level)}</Choice>;
                    })}
                </div>
            )}
            <LevelNews level={name(props.value)} disabled={disabled} t={t} />
            {toolsWords && (
                <button type="button" aria-label={toolsWords} title={toolsWords} onClick={() => effort.setToolsNote((open) => !open)} className="flex text-text-muted hover:text-text-primary">
                    <Icon name="info" size={12} />
                </button>
            )}
            {effort.toolsNote && toolsWords && <Note>{toolsWords}</Note>}
            {effort.capNote && (
                <Note>
                    {t("effortMaxOffInChat")}{" "}
                    {props.onAllowMax && (
                        <button type="button" onClick={() => { effort.setCapNote(false); props.onAllowMax!(); }} className="text-text-primary underline underline-offset-2 decoration-rule-strong hover:decoration-current">
                            {t("effortAllowInSettings")}
                        </button>
                    )}
                </Note>
            )}
        </div>
    );
}

import { useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { EFFORT_ORDER } from "../ai/effort";
import { effortName } from "../settings/pages";
import type { EffortLevel } from "../types";
import { Icon } from "../ui";
import { createFigure, drawLineup, FACE_COLS, HEAD_COLS, HEAD_ROWS } from "./effortFigures";
import { prefersStill } from "./effortMotion";
import { cellSize } from "./effortPixels";
import { pixelTheme } from "./effortTheme";
import { effortAge, levelAt, placeOf, useDrag, useEffortLevel, type EffortControlProps } from "./useEffortLevel";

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
            const off = (way: number) => Math.round(way / scale / cell) * cell - way / scale;
            el.style.translate = `${off(a.left - b.left)}px ${off(a.bottom - b.top)}px`;
        };
        snap();
        const watch = new ResizeObserver(snap);
        watch.observe(box);
        watch.observe(el.closest("[data-testid=effort-gauge]") ?? el);
        return () => watch.disconnect();
    }, [ref]);
}

function Figure({ age, auto }: { age: number; auto: boolean }) {
    const place = useRef<HTMLSpanElement>(null);
    const canvas = useRef<HTMLCanvasElement>(null);
    const picture = useRef<HTMLImageElement>(null);
    const figure = useRef<ReturnType<typeof createFigure> | null>(null);
    const start = useRef({ age, auto });
    useGrid(place);

    useLayoutEffect(() => {
        const el = canvas.current!;
        const drawn = createFigure(el, picture.current!, () => pixelTheme(el), start.current);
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
        start.current = { age, auto };
        figure.current?.show(start.current, prefersStill());
    }, [age, auto]);

    const cell = cellSize();
    return (
        <span ref={place} className="effort-figure" style={{ width: HEAD_COLS * cell }} data-effort-origin="" data-effort-bare="">
            <canvas ref={canvas} style={{ height: HEAD_ROWS * cell }} />
            <img ref={picture} alt="" decoding="sync" draggable={false} />
        </span>
    );
}

/** Five cells: how many levels there are, and which one is on. On Auto none is. */
function Pips({ index, top }: { index: number; top: number }) {
    return (
        <span className="effort-pips" aria-hidden="true">
            {EFFORT_ORDER.map((one, i) => <i key={one} data-on={i === index || undefined} data-locked={i > top || undefined} />)}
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

/** All five figures side by side with their names. None of them is lit on Auto. */
function Lineup({ chosen, top, name }: { chosen: number; top: number; name: (level: EffortLevel) => string }) {
    const canvas = useRef<HTMLCanvasElement>(null);
    useLayoutEffect(() => {
        const el = canvas.current!;
        const draw = (up: number) => drawLineup(el, pixelTheme(el), chosen, up);
        if (prefersStill()) return draw(0);
        const hops = [2, 1, 0];
        draw(hops.shift()!);
        const timer = window.setInterval(() => {
            draw(hops.shift()!);
            if (!hops.length) window.clearInterval(timer);
        }, 83);
        return () => window.clearInterval(timer);
    }, [chosen]);
    return (
        <>
            <canvas ref={canvas} />
            <span className="effort-names" aria-hidden="true">
                {EFFORT_ORDER.map((one, i) => (
                    <span key={one} data-on={i === chosen || undefined}>
                        {i > top && <Icon name="lock-simple" size={12} />}
                        {name(one)}
                    </span>
                ))}
            </span>
        </>
    );
}

/** The animal at the age of the level, and the level's name. A press opens all five ages, and the same press can slide along them. */
export function EffortPixelControl(props: EffortControlProps) {
    const { t, sent, tight } = props;
    const effort = useEffortLevel(props);
    const { top, disabled, name, shown } = effort;
    const root = useRef<HTMLDivElement>(null);
    const panel = useRef<HTMLDivElement>(null);
    const [open, setOpen] = useState<number | null>(null);
    const [over, setOver] = useState<number | null>(null);
    const wasOpen = useRef(false);
    const width = FACE_COLS * 5 * cellSize();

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

    const under = (event: PointerEvent): number | null => {
        const box = panel.current?.getBoundingClientRect();
        if (!box || event.clientY > box.bottom + 4 || event.clientY < box.top - 40) return null;
        const across = (event.clientX - box.left) / box.width;
        const auto = panel.current!.querySelector(".effort-auto")!.getBoundingClientRect();
        if (event.clientY >= auto.top) return -1;
        const at = getComputedStyle(panel.current!).direction === "rtl" ? 1 - across : across;
        return Math.min(4, Math.max(0, Math.floor(at * 5)));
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
            setOpen(Math.max(6 - before, Math.min(-4, form.width / scale - before - width - 28)));
        },
        onMove: (event) => { if (!disabled) setOver(under(event)); },
        onEnd: (event, cancelled) => {
            if (disabled) return;
            const at = cancelled ? null : under(event);
            if (at !== null) {
                effort.pick(levelAt(at));
                if (wasOpen.current && levelAt(at) === props.value) props.onAgain?.();
                close();
            } else if (cancelled || wasOpen.current || over !== null) close();
        },
    });
    const reading = over === null ? shown : levelAt(over);
    const { toolsWords } = effort;
    return (
        <div ref={root} className="relative flex items-center">
            <div {...effort.slider} onPointerDown={down} onClick={disabled ? effort.ask : undefined} className="effort-control" data-tight={tight || undefined} data-disabled={disabled || undefined} data-ask={effort.canAsk || undefined} data-open={open !== null || undefined}>
                <Figure age={effortAge({ ...props, value: shown })} auto={shown === "auto"} />
                <span className="effort-side" data-effort-bare="">
                    <LevelWord level={shown} sent={disabled ? "off" : sent} name={name} />
                    <Pips index={placeOf(shown)} top={top} />
                </span>
            </div>
            {open !== null && (
                <div ref={panel} className="effort-lineup" onPointerDown={down} style={{ insetInlineStart: open, width: width + 20 }}>
                    <Lineup chosen={placeOf(reading)} top={top} name={name} />
                    <span className="effort-auto" aria-hidden="true" data-on={reading === "auto" || undefined}>
                        <b>{effortName(t, "auto", props.endpointDefault)}</b> {t("effortAutoHint")}
                    </span>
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
                    <button type="button" onClick={() => { effort.setCapNote(false); props.onAllowMax(); }} className="text-text-primary underline underline-offset-2 decoration-rule-strong hover:decoration-current">
                        {t("effortAllowInSettings")}
                    </button>
                </Note>
            )}
        </div>
    );
}

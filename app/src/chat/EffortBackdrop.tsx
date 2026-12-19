import { useEffect, useRef } from "react";
import { EFFORT_ORDER } from "../ai/effort";
import type { EffortLevel } from "../types";
import { createEffortBackdrop, type EffortBackdrop as Engine } from "./effortFx";

export interface EffortBackdropProps {
    level: EffortLevel;
    /** While a turn runs or the model cannot think, a change plays nothing. */
    quiet: boolean;
}

/** The accent and theme where the canvas sits, so a themed subtree such as the gallery reads right. */
const themeOf = (el: HTMLElement) => () => ({
    base: getComputedStyle(el).getPropertyValue("--ember-2") || "#D55E00",
    dark: Boolean(el.closest(".dark")),
});

/** The canvas behind the composer that plays each thinking level's effect when the gauge moves. */
export function EffortBackdrop({ level, quiet }: EffortBackdropProps) {
    const canvasRef = useRef<HTMLCanvasElement>(null);
    const engine = useRef<Engine | null>(null);
    const last = useRef(level);

    useEffect(() => {
        const canvas = canvasRef.current;
        if (!canvas) return;
        const e = createEffortBackdrop(canvas, themeOf(canvas));
        engine.current = e;
        return () => {
            e.destroy();
            engine.current = null;
        };
    }, []);

    useEffect(() => {
        const from = EFFORT_ORDER.indexOf(last.current);
        const to = EFFORT_ORDER.indexOf(level);
        last.current = level;
        const canvas = canvasRef.current;
        if (from === to || quiet || !canvas || !engine.current) return;
        if (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return;
        const box = canvas.getBoundingClientRect();
        const gauge = canvas.closest("form")?.querySelector('[data-testid="effort-gauge"]')?.getBoundingClientRect();
        const origin = gauge ? { x: gauge.left - box.left + gauge.width / 2, y: gauge.top - box.top + gauge.height / 2 } : { x: 26, y: box.height - 46 };
        engine.current.play(from, to, origin);
        // quiet is read at the moment of the change only.
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [level]);

    return (
        <div aria-hidden="true" data-testid="effort-backdrop" className="pointer-events-none absolute inset-0 overflow-hidden rounded-lg">
            <canvas ref={canvasRef} className="block h-full w-full [image-rendering:pixelated]" />
        </div>
    );
}

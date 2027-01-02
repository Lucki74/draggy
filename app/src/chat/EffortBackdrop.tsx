import { useEffect, useRef } from "react";
import { EFFORT_ORDER } from "../ai/effort";
import type { EffortLevel } from "../types";
import { createEffortBackdrop, type EffortBackdrop as Engine } from "./effortFx";

export interface EffortBackdropProps {
    level: EffortLevel;
    /** While the model cannot think, a change plays nothing. */
    quiet: boolean;
}

/** Auto lights no cell, as Off does, so it plays from and to the same place. */
const depthOf = (level: EffortLevel) => (level === "auto" ? 0 : EFFORT_ORDER.indexOf(level));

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
        const from = depthOf(last.current);
        const to = depthOf(level);
        last.current = level;
        const canvas = canvasRef.current;
        if (from === to || quiet || !canvas || !engine.current) return;
        if (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return;
        const box = canvas.getBoundingClientRect();
        const gauge = canvas.closest("form")?.querySelector('[data-testid="effort-gauge"]')?.getBoundingClientRect();
        const origin = gauge ? { x: gauge.left - box.left + gauge.width / 2, y: gauge.top - box.top + gauge.height / 2 } : { x: box.width / 2, y: box.height / 2 };
        engine.current.play(from, to, origin);
        // quiet is read at the moment of the change only.
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [level]);

    return (
        <div aria-hidden="true" data-testid="effort-backdrop" className="pointer-events-none absolute inset-0 z-10 overflow-hidden rounded-lg">
            <canvas ref={canvasRef} className="block h-full w-full [image-rendering:pixelated]" />
        </div>
    );
}

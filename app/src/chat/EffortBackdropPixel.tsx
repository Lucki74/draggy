import { useEffect, useRef } from "react";
import type { EffortLevel } from "../types";
import { CELL, type Rect } from "./effortPixels";
import { createEffortStage, type EffortEngine } from "./effortStage";
import { pixelTheme } from "./effortTheme";
import { prefersStill } from "./effortMotion";

/** The width of one line as the page itself sets it. */
function textWidth(text: string, style: CSSStyleDeclaration): number {
    const line = document.createElement("span");
    line.textContent = text;
    line.style.cssText = "position:fixed;visibility:hidden;white-space:pre";
    for (const name of ["font-family", "font-size", "font-weight", "letter-spacing"]) line.style.setProperty(name, style.getPropertyValue(name));
    document.body.append(line);
    const width = line.offsetWidth;
    line.remove();
    return width;
}

/** What has to stay readable in the box, in CSS px from its top left. */
interface Words {
    /** The typed line or its placeholder; several lines are one place. */
    line: Rect | null;
    /** The control's figure and name, and every button, with a cell of air. */
    pills: Rect[];
}

function wordsIn(form: HTMLElement, box: DOMRect, scale: number): Words {
    const near = (place: { left: number; top: number; width: number; height: number }): Rect => ({ x: (place.left - box.left) / scale, y: (place.top - box.top) / scale, w: place.width / scale, h: place.height / scale });
    const pills = [...form.querySelectorAll<HTMLElement>("button, [data-effort-bare]")].map((el): Rect => {
        const place = near(el.getBoundingClientRect());
        return { x: place.x - CELL, y: place.y - CELL, w: place.w + 2 * CELL, h: place.h + 2 * CELL, kind: "effortBare" in el.dataset ? "bare" : "pill" };
    });
    const field = form.querySelector("textarea");
    if (!field) return { line: null, pills };
    const place = near(field.getBoundingClientRect());
    const style = getComputedStyle(field);
    const text = field.value || field.placeholder;
    const [start, above, below] = [style.paddingInlineStart, style.paddingTop, style.paddingBottom].map((length) => parseFloat(length) || 0);
    const width = Math.max(...text.split("\n").map((row) => textWidth(row, style))) + 2 * CELL;
    if (width + start >= place.w) return { line: place, pills };
    const x = style.direction === "rtl" ? place.x + place.w - start - width + CELL : place.x + start - CELL;
    return { line: { x, y: place.y + above - CELL, w: width, h: place.h - above - below + 2 * CELL }, pills };
}

/** The room for wings and tail behind the head, and the room its owner needs in front of it, px. */
const FACE = 62;
const FRONT = 90;

/** Where the animal stands, px from the start edge: its face beyond the end of the text, for its feet may be behind a button.
 * Beside a long text, the middle of the free place in the bottom row. */
function standIn({ line, pills }: Words, width: number, height: number, mirrored: boolean): number {
    const from = (place: Rect) => (mirrored ? width - place.x - place.w : place.x);
    const past = line ? from(line) + line.w + FACE : 0;
    if (past <= width - FRONT) return Math.max(past, width * 0.4);
    const row = pills.filter((pill) => pill.y + pill.h > height - 24).sort((a, b) => from(a) - from(b));
    let [start, end, last] = [0, 0, 0];
    for (const pill of row) {
        if (last > 0 && from(pill) - last > end - start) [start, end] = [last, from(pill)];
        last = Math.max(last, from(pill) + pill.w);
    }
    return end - start < 80 ? width / 2 : (start + end) / 2;
}

/** The pixel scenes behind the text and the buttons of the message box. `age` is how old the animal is at this level, which on Auto
 * can change by itself, without a scene. A new number in `again` plays the scene of the same level once more. */
export function EffortBackdropPixel({ level, age, again, quiet }: { level: EffortLevel; age: number; again: number; quiet: boolean }) {
    const ref = useRef<HTMLCanvasElement>(null);
    const engine = useRef<EffortEngine | null>(null);
    const last = useRef({ level, age });
    const seen = useRef(again);

    useEffect(() => {
        const canvas = ref.current!;
        const calm = () => {
            const box = canvas.parentElement!.getBoundingClientRect();
            const { line, pills } = wordsIn(canvas.closest("form")!, box, box.width / canvas.parentElement!.offsetWidth || 1);
            return line ? [...pills, line] : pills;
        };
        const stage = createEffortStage(canvas, () => pixelTheme(canvas, calm()));
        engine.current = stage;
        const watch = new ResizeObserver(() => stage.resize());
        watch.observe(canvas.parentElement!);
        return () => {
            watch.disconnect();
            stage.destroy();
            engine.current = null;
        };
    }, []);

    useEffect(() => {
        const before = last.current;
        last.current = { level, age };
        // A level picked at the age Auto had already shows its whole scene; the egg has none to show.
        const encore = seen.current !== again || (before.level === "auto" && level !== "auto" && age > 0);
        seen.current = again;
        const host = ref.current?.parentElement;
        if ((before.level === level || before.age === age) && !encore) return;
        if (quiet || !host || prefersStill()) return;
        const box = host.getBoundingClientRect();
        const scale = box.width / host.offsetWidth || 1;
        const form = host.closest("form")!;
        const at = form.querySelector("[data-effort-origin]")?.getBoundingClientRect();
        const stand = standIn(wordsIn(form, box, scale), host.offsetWidth, host.offsetHeight, getComputedStyle(form).direction === "rtl");
        engine.current?.play(before.age, age, at ? { x: (at.left + at.width / 2 - box.left) / scale, y: (at.bottom - box.top) / scale } : { x: host.offsetWidth / 2, y: host.offsetHeight }, stand);
        // quiet is read at the moment of the change only.
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [level, age, again]);

    return (
        <div aria-hidden="true" data-testid="effort-backdrop" className="pointer-events-none absolute inset-0 overflow-hidden rounded-lg">
            <canvas ref={ref} className="effort-scene" />
        </div>
    );
}

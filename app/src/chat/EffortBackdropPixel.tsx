import { useEffect, useEffectEvent, useRef } from "react";
import type { EffortLevel } from "../types";
import { CELL, type Rect } from "./effortPixels";
import { createEffortStage, type EffortEngine } from "./effortStage";
import { pixelTheme } from "./effortTheme";
import { prefersStill } from "./effortMotion";
import { placeOf } from "./useEffortLevel";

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
/** The same for the robot dragon: behind it its whole tail or only its head, in front of it all five ages or one. */
const ROBOT = { tail: 116, head: 34, five: 296, one: 94 };

/** Where the animal stands, px from the start edge: its face beyond the end of the text, for its feet may be behind a button.
 * Beside a long text, the middle of the free place in the bottom row. Null for the robot dragon, which must show its face. */
function standIn({ line, pills }: Words, width: number, height: number, mirrored: boolean, robot: boolean): number | null {
    const from = (place: Rect) => (mirrored ? width - place.x - place.w : place.x);
    const end = line ? from(line) + line.w : 0;
    if (robot) {
        if (end + ROBOT.head > width - ROBOT.one) return null;
        return Math.max(end + ROBOT.head, Math.min(Math.max(end + ROBOT.tail, width * 0.4), width - ROBOT.five));
    }
    const past = line ? end + FACE : 0;
    if (past <= width - FRONT) return Math.max(past, width * 0.4);
    const row = pills.filter((pill) => pill.y + pill.h > height - 24).sort((a, b) => from(a) - from(b));
    let [start, stop, last] = [0, 0, 0];
    for (const pill of row) {
        if (last > 0 && from(pill) - last > stop - start) [start, stop] = [last, from(pill)];
        last = Math.max(last, from(pill) + pill.w);
    }
    return stop - start < 80 ? width / 2 : (start + stop) / 2;
}

/** What the robot dragon nods at where nobody knows the level Auto comes to: another one each time, for it is the model's own choice. */
const ANY = [2, 3, 1];

/** The pixel scenes behind the text and the buttons of the message box. `known` is the level Auto comes to, where that is known.
 * A new number in `again` plays the scene of the same level once more. On `hold` a new level has to wait for its scene.
 * `onPlay` hears when a scene begins and when it is over. */
export function EffortBackdropPixel({ level, known, again, quiet, hold = false, onPlay }: { level: EffortLevel; known: number | null; again: number; quiet: boolean; hold?: boolean; onPlay?: (playing: boolean) => void }) {
    const ref = useRef<HTMLCanvasElement>(null);
    const engine = useRef<EffortEngine | null>(null);
    const last = useRef(level);
    const seen = useRef(again);
    const choices = useRef(0);
    const tell = useEffectEvent((playing: boolean) => onPlay?.(playing));

    useEffect(() => {
        const canvas = ref.current!;
        const calm = () => {
            const box = canvas.parentElement!.getBoundingClientRect();
            const { line, pills } = wordsIn(canvas.closest("form")!, box, box.width / canvas.parentElement!.offsetWidth || 1);
            return line ? [...pills, line] : pills;
        };
        const stage = createEffortStage(canvas, () => pixelTheme(canvas, calm()), (playing) => tell(playing));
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
        if (hold) return;
        const before = last.current;
        last.current = level;
        const encore = seen.current !== again;
        seen.current = again;
        const host = ref.current?.parentElement;
        if (before === level && !encore) return;
        if (quiet || !host || prefersStill()) return;
        const box = host.getBoundingClientRect();
        const scale = box.width / host.offsetWidth || 1;
        const form = host.closest("form")!;
        const at = form.querySelector("[data-effort-origin]")?.getBoundingClientRect();
        const auto = level === "auto";
        const stand = standIn(wordsIn(form, box, scale), host.offsetWidth, host.offsetHeight, getComputedStyle(form).direction === "rtl", auto);
        if (stand === null) return engine.current?.leave();
        const origin = at ? { x: (at.left + at.width / 2 - box.left) / scale, y: (at.bottom - box.top) / scale } : { x: host.offsetWidth / 2, y: host.offsetHeight };
        engine.current?.play(placeOf(before), placeOf(level), origin, stand, auto ? (known ?? ANY[choices.current++ % ANY.length]) : undefined);
        // known and quiet are read at the moment of the change only.
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [level, again, hold]);

    return (
        <div aria-hidden="true" data-testid="effort-backdrop" className="pointer-events-none absolute inset-0 overflow-hidden rounded-lg">
            <canvas ref={ref} className="effort-scene" hidden />
        </div>
    );
}

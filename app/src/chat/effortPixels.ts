import { contrast, mix, toRgb, type Rgb } from "../app/color";

/** One cell of the grid in CSS px. The control and the box share it, so no two pixel sizes ever meet. */
export const CELL = 2;
/** Twelve pictures a second, on a clock everybody shares. */
export const FRAME = 1000 / 12;

/** The tones of the accent, dark to pale: the ramp of the effects before this one. */
export const TONES = "ODMBLXHY";
export type Tone = "O" | "D" | "M" | "B" | "L" | "X" | "H" | "Y";

/** `pill`: the place is a button with round ends. `bare`: the control, where only a shadow is left. Otherwise a line of text. */
export interface Rect { x: number; y: number; w: number; h: number; kind?: "pill" | "bare" }

export interface PixelTheme {
    /** The accent, --ember-2 where the canvas sits. */
    base: string;
    dark: boolean;
    /** The colour of typed text and of the box behind it. */
    text: string;
    surface: string;
    /** Where words stand, in CSS px from the top left of the box. */
    calm: readonly Rect[];
}

const WHITE: Rgb = [255, 255, 255];
const BLACK: Rgb = [0, 0, 0];
const AA = 4.5;
/** Behind a button, which lays its own tint and a thin icon over the picture. */
const BUTTON = 6;

export function ramp(base: Rgb, dark: boolean): Rgb[] {
    return [
        mix(base, BLACK, dark ? 0.72 : 0.62), mix(base, BLACK, 0.42), mix(base, BLACK, 0.25), base,
        mix(base, WHITE, 0.38), mix(base, WHITE, 0.7), mix(base, WHITE, dark ? 0.85 : 0.55), mix(base, WHITE, 0.95),
    ];
}

/** An accent too pale for the box behind it, such as yellow on white, takes darker tones of its own ramp. */
function deepen(tones: Rgb[], seen: number): Rgb[] {
    const by = seen < 1.7 ? 2 : seen < 2.6 ? 1 : 0;
    return tones.map((tone, i) => (i === tones.length - 1 ? tone : tones[Math.max(0, i - by)]));
}

/** Moves a tone toward the box until the text on top of it reads. */
export function hush(tone: Rgb, text: Rgb, surface: Rgb, wanted = AA): Rgb {
    let out = mix(tone, surface, 0.35);
    for (let step = 0; step < 12 && contrast(out, text) < wanted; step++) out = mix(out, surface, 0.2);
    return out;
}

/** What is left of a tone behind the control, whose own figure and name stand in the same accent. */
export const faint = (tone: Rgb, surface: Rgb): Rgb => mix(tone, surface, 0.88);

const word = ([red, green, blue]: Rgb) => ((255 << 24) | (Math.round(blue) << 16) | (Math.round(green) << 8) | Math.round(red)) >>> 0;

/** How quiet the cells round a quiet place are, from its edge outward. */
const EDGES = { bare: [3, 3, 2, 2], pill: [2, 2, 1], line: [1, 1] };

const BAYER = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
/** Ordered dither: true for `share` (0 to 1) of the cells, always the same ones. */
export const dither = (x: number, y: number, share: number) => share > (BAYER[(y & 3) * 4 + (x & 3)] + 0.5) / 16;

/** The pale tones vanish on a light box, so loose cells step down the ramp there. Outlined figures keep their tones. */
const INK: Record<string, Tone> = { Y: "D", H: "M", L: "B", X: "L" };

/** The size of a cell in CSS px: a whole number of the screen's own pixels. */
export function cellSize() {
    const dpr = window.devicePixelRatio || 1;
    return Math.max(1, Math.round(CELL * dpr)) / dpr;
}

/** A canvas with one pixel per cell, stretched with hard edges. Nothing here is ever blended.
 * Without a size it covers its parent. */
export function createScreen(canvas: HTMLCanvasElement, size?: { cols: number; rows: number }) {
    const ctx = canvas.getContext("2d");
    let cells = new Uint8Array(0);
    let image: ImageData | null = null;
    /** Every tone as it is, at the end of a line of text, behind the line, behind a button and behind the control. */
    let tones: Uint32Array[] = [];
    /** Which of these counts for each cell. */
    let quiet = new Uint8Array(0);
    let light = false;
    const screen = {
        cols: 0,
        rows: 0,
        cell: CELL,
        resize() {
            const box = canvas.parentElement!;
            screen.cell = cellSize();
            const cols = size?.cols ?? Math.ceil(box.clientWidth / screen.cell);
            const rows = size?.rows ?? Math.ceil(box.clientHeight / screen.cell);
            if (cols === screen.cols && rows === screen.rows) return false;
            canvas.width = screen.cols = cols;
            canvas.height = screen.rows = rows;
            canvas.style.width = `${cols * screen.cell}px`;
            canvas.style.height = `${rows * screen.cell}px`;
            cells = new Uint8Array(cols * rows);
            quiet = new Uint8Array(cols * rows);
            image = ctx?.createImageData(Math.max(1, cols), Math.max(1, rows)) ?? null;
            return true;
        },
        theme(theme: PixelTheme) {
            const text = toRgb(theme.text);
            const surface = toRgb(theme.surface);
            const loud = deepen(ramp(toRgb(theme.base), theme.dark), contrast(toRgb(theme.base), surface));
            light = !theme.dark;
            const half = (tone: Rgb) => hush(tone, text, surface).map((part, i) => Math.round((part + tone[i]) / 2)) as Rgb;
            tones = [(tone: Rgb) => tone, half, (tone: Rgb) => hush(tone, text, surface), (tone: Rgb) => hush(tone, text, surface, BUTTON), (tone: Rgb) => faint(tone, surface)]
                .map((change) => Uint32Array.from([0, ...loud.map((tone) => word(change(tone)))]));
            quiet.fill(0);
            for (const place of theme.calm) {
                const [x0, y0, x1, y1] = [Math.floor(place.x / screen.cell), Math.floor(place.y / screen.cell), Math.ceil((place.x + place.w) / screen.cell), Math.ceil((place.y + place.h) / screen.cell)];
                const steps = EDGES[place.kind ?? "line"];
                const edge = steps.length;
                // A button has round ends.
                const round = place.kind === "pill" ? (y1 - y0) / 2 : 0;
                for (let y = Math.max(0, y0 - edge); y < Math.min(screen.rows, y1 + edge); y++) {
                    for (let x = Math.max(0, x0 - edge); x < Math.min(screen.cols, x1 + edge); x++) {
                        const [dx, dy] = [Math.max(0, x0 + round - x - 0.5, x + 0.5 - x1 + round), Math.max(0, y0 + round - y - 0.5, y + 0.5 - y1 + round)];
                        const beyond = Math.max(0, Math.round(Math.hypot(dx, dy) - round + (round ? 0 : 0.49)));
                        const level = beyond ? (steps[beyond - 1] ?? 0) : place.kind === "pill" ? 3 : place.kind ? 4 : 2;
                        const i = y * screen.cols + x;
                        quiet[i] = Math.max(quiet[i], level);
                    }
                }
            }
        },
        clear() { cells.fill(0); },
        copy: () => cells.slice(),
        /** An older picture of the same size, `share` of its cells. */
        lay(old: Uint8Array, share: number) {
            if (old.length !== cells.length) return;
            for (let i = 0; i < old.length; i++) if (old[i] && dither(i % screen.cols, Math.floor(i / screen.cols), share)) cells[i] = old[i];
        },
        /** One cell of a figure. */
        put(x: number, y: number, tone: string) {
            if (x >= 0 && y >= 0 && x < screen.cols && y < screen.rows) cells[y * screen.cols + x] = TONES.indexOf(tone) + 1;
        },
        /** One loose cell: a spark, a drop, a star. */
        ink(x: number, y: number, tone: string) { screen.put(x, y, light ? (INK[tone] ?? tone) : tone); },
        /** A figure written as lines of tones, "." for nothing. */
        sprite(lines: readonly string[], x: number, y: number, flip = false) {
            for (let j = 0; j < lines.length; j++) {
                const line = lines[j];
                for (let i = 0; i < line.length; i++) if (line[i] !== ".") screen.put(x + (flip ? line.length - 1 - i : i), y + j, line[i]);
            }
        },
        show() {
            if (!ctx || !image) return;
            const out = new Uint32Array(image.data.buffer);
            for (let i = 0; i < cells.length; i++) out[i] = tones[quiet[i]][cells[i]];
            ctx.putImageData(image, 0, 0);
        },
    };
    return screen;
}
export type Screen = ReturnType<typeof createScreen>;

/** Shows a canvas that has come to rest as a plain picture. A canvas is a layer of its own to the browser, even when nothing
 * on it moves, and then every key typed beside it shows a frame later. */
export function createRest(canvas: HTMLCanvasElement, picture: HTMLImageElement) {
    const show = (resting: boolean) => {
        picture.hidden = !resting;
        canvas.hidden = resting;
    };
    show(false);
    return {
        rest() {
            picture.onload = () => show(true);
            picture.style.width = canvas.style.width;
            picture.style.height = canvas.style.height;
            picture.src = canvas.toDataURL();
        },
        move() {
            picture.onload = null;
            show(false);
        },
    };
}

/** Calls `draw` with the number of the picture, twelve times a second, until it says it is done. */
export function createReel(draw: (frame: number) => boolean) {
    let raf = 0;
    let start = 0;
    let shown = -1;
    const turn = (now: number) => {
        raf = 0;
        const frame = Math.max(0, Math.floor((now - start) / FRAME));
        if (frame !== shown) {
            shown = frame;
            if (!draw(frame)) return;
        }
        raf = requestAnimationFrame(turn);
    };
    return {
        get running() { return raf !== 0; },
        /** From picture 0, shown with the next screen refresh. */
        play() { start = performance.now(); shown = -1; raf ||= requestAnimationFrame(turn); },
        stop() { cancelAnimationFrame(raf); raf = 0; },
    };
}

import { logSwallow } from "../logger";
import { EFFORT_FILMS, type FilmName } from "./effortFilms";
import { createReel, createScreen, dither, type PixelTheme } from "./effortPixels";
import { HEADS } from "./effortSprites";
import { effortStory, type Shot } from "./effortStory";

/** A place in the box, CSS px from its top left. */
interface Spot { x: number; y: number }

export interface EffortEngine {
    /** The same level twice plays its whole scene again. `origin`: foot of the figure in the control. `stand`: where the animal shall stand, px from the start edge. */
    play(from: number, to: number, origin: Spot, stand: number): void;
    resize(): void;
    destroy(): void;
}

const MAX = 4;
const FILM_TONES = ".ODMBLXY";
/** Pictures the small figure is in the air, from the control to its place in the box or back. */
const JUMP = 5;
/** Pictures an animal takes to dissolve when something else comes. */
const GOES = 4;
const DAY = "draggy.dragonDay";

/** The full dragon once a day, then a short one: some people pick Max many times. */
function firstToday(): boolean {
    const today = new Date().toDateString();
    try {
        if (localStorage.getItem(DAY) === today) return false;
        localStorage.setItem(DAY, today);
    } catch (error) {
        logSwallow("chat", error, "without storage every dragon is the full one");
    }
    return true;
}

/** Plays the animal in the box. A new change starts from the picture on screen, whatever it is. */
export function createEffortStage(canvas: HTMLCanvasElement, theme: () => PixelTheme): EffortEngine {
    const screen = createScreen(canvas);
    const desk = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
    const films = new Map<FilmName, HTMLImageElement>();
    const form = canvas.closest("form");
    let shots: Shot[] = [];
    /** Picture of `shots` on screen; below zero while the animal is still to come. */
    let at = -1;
    /** What was on screen when the change came, and how much of it is left. */
    let ghost = { cells: new Uint8Array(0), left: 0 };
    /** Foot of the figure in the control, in cells from the start edge. */
    let home = { x: 0, y: 0 };
    /** Sent away: it dissolves where it is. */
    let left = Infinity;
    let ready = false;
    let run = 0;
    let middle = 0;
    let mirrored = false;
    const flip = (x: number) => (mirrored ? screen.cols - 1 - x : x);

    /** `flash`: all of it in one light tone, the moment it changes its size. */
    function draw({ film, picture }: Shot, share: number, flash = false) {
        const strip = films.get(film);
        if (!strip || !desk) return;
        const { cols, rows, across, ground, stand } = EFFORT_FILMS.films[film];
        // The big dragon hangs in the air and flies out over the end of the box, the others stand on its lower edge.
        const x0 = ground === null ? Math.max(screen.cols - cols, middle - stand) : middle - stand;
        const top = ground === null ? Math.round((screen.rows - rows) / 2) : screen.rows - 2 - ground;
        desk.canvas.width = cols;
        desk.canvas.height = rows;
        desk.drawImage(strip, (picture % across) * cols, Math.floor(picture / across) * rows, cols, rows, 0, 0, cols, rows);
        const grey = desk.getImageData(0, 0, cols, rows).data;
        for (let y = Math.max(0, -top); y < Math.min(rows, screen.rows - top); y++) {
            for (let x = Math.max(0, -x0); x < Math.min(cols, screen.cols - x0); x++) {
                const tone = Math.round(grey[(y * cols + x) * 4] / 36);
                if (!tone || !dither(x0 + x, top + y, share)) continue;
                if (flash) screen.ink(flip(x0 + x), top + y, "L");
                else screen.put(flip(x0 + x), top + y, FILM_TONES[tone]);
            }
        }
    }

    /** The small figure on its way: 0 is in the control, 1 is where the big one stands. */
    function jump(level: number, way: number) {
        const lines = HEADS[level];
        const middleOf = (share: number) => home.x + (middle - home.x) * share;
        const foot = (share: number) => home.y + (screen.rows - 2 - home.y) * share - Math.sin(share * Math.PI) * 16;
        for (const [i, tone] of ["M", "L", "X"].entries()) {
            const behind = way - (3 - i) * 0.07;
            if (behind > 0 && behind < 1) for (const dot of [0, 1, 2, 3]) screen.ink(flip(Math.round(middleOf(behind)) + (dot & 1)), Math.round(foot(behind)) - 9 + (dot >> 1), tone);
        }
        const x = Math.round(middleOf(way) - lines[0].length / 2);
        screen.sprite(lines, mirrored ? screen.cols - x - lines[0].length : x, Math.round(foot(way)) - lines.length, mirrored);
    }

    const reel = createReel(() => {
        screen.clear();
        if (ghost.left > 0) screen.lay(ghost.cells, --ghost.left / GOES);
        if (ready || at < -1) at++;
        left--;
        // The big dragon leaves by itself, the others go home.
        const last = shots.length - 1 + (shots.at(-1)?.level === MAX ? 0 : JUMP + 1);
        // Without shots, because a film couldn't be loaded, only the old picture still has to go.
        const more = shots.length > 0 && at <= last && left > 0;
        if (more && at < 0) jump(shots[0].level, 1 + (at + 1) / JUMP - (ready ? 0 : 0.02));
        else if (more && at < shots.length) draw(shots[at], Math.min(1, left / GOES), at === 0 && !ghost.left);
        else if (more && at === shots.length) draw(shots[at - 1], 1, true);
        else if (more) jump(shots.at(-1)!.level, 1 - (at - shots.length) / (JUMP + 1));
        screen.show();
        if (more || ghost.left > 0) return true;
        end();
        return false;
    });

    function end() {
        run++;
        // Even an empty canvas would stay a layer of its own, and slow down typing.
        canvas.hidden = true;
        shots = [];
        films.clear();
        form?.removeEventListener("submit", leave);
        form?.removeEventListener("input", dress);
    }
    /** Something else needs the box: the animal goes where it stands. */
    function leave() {
        left = Math.min(left, GOES);
    }
    /** Typing changes where words stand. */
    const dress = () => screen.theme(theme());

    return {
        play(from, to, origin, place) {
            const busy = reel.running;
            const now = busy ? shots[Math.min(Math.max(0, at), shots.length - 1)] : undefined;
            if (!busy) screen.resize();
            canvas.hidden = false;
            dress();
            mirrored = getComputedStyle(canvas).direction === "rtl";
            middle = Math.round(place / screen.cell);
            const seen = busy && at >= 0;
            // Several levels in a flash: the animal still grows from where it stood before the first of them.
            const start = now && from !== to ? now.level : from;
            const long = to === MAX && (from === to || firstToday());
            shots = effortStory(start === to ? Math.abs(to - 1) : start, to, long);
            // Back to the age it already has: it only has to finish.
            if (start === to && from !== to) shots = shots.slice(-1);
            ghost = { cells: seen ? screen.copy() : ghost.cells, left: seen ? GOES : 0 };
            home = { x: flip(Math.round(origin.x / screen.cell)), y: Math.round(origin.y / screen.cell) };
            left = Infinity;
            at = seen ? -1 : -JUMP - 1;
            const mine = ++run;
            const missing = [...new Set(shots.map(({ film }) => film))].filter((film) => !films.has(film));
            ready = missing.length === 0;
            void Promise.all(missing.map(async (film) => {
                const image = new Image();
                image.src = EFFORT_FILMS.films[film].url;
                await image.decode();
                films.set(film, image);
            })).then(() => { if (mine === run) ready = true; }, (error: unknown) => {
                logSwallow("chat", error, "without its film a change of level plays no scene");
                if (mine !== run) return;
                shots = [];
                ready = true;
            });
            form?.addEventListener("submit", leave);
            form?.addEventListener("input", dress);
            if (!busy) reel.play();
        },
        resize() {
            if (!reel.running) return;
            screen.resize();
            dress();
        },
        destroy() {
            reel.stop();
            end();
        },
    };
}

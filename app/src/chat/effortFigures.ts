import { ABOVE, actOf, drawPose, GLANCE, HEAD_COLS, HEAD_ROWS, headOf, SIDE, type Pose } from "./effortActs";
import { createReel, createScreen, type PixelTheme, type Screen } from "./effortPixels";
import { AUTO } from "./effortStory";

/** All cells of a figure in one tone. */
export const shape = (lines: readonly string[], tone: string) => lines.map((line) => line.replace(/[^.]/g, tone));
/** A level that is not on: its figure in two quiet tones, dark lines and all. */
export const quiet = (lines: readonly string[], dark: boolean) => lines.map((line) => line.replace(/[^.]/g, (tone) => (dark ? ("OD".includes(tone) ? "O" : "D") : "ODM".includes(tone) ? "X" : "H")));

/** Rows a figure stands above its floor, picture by picture: it jumps up to a higher level and drops down to a lower one. */
export const HOP = [0, 1, 3, 3, 1, -1, 0, 1, 0];
const DOWN = [0, 3, 1, -2, -1, 0];

/** One figure turns into another and lands. */
const change = (from: number, to: number): Pose[] =>
    (to > from || to === AUTO ? HOP : DOWN).map((up, i) => ({ up, head: i === 0 ? headOf(from) : undefined, flash: i < 2 }));

/** From one look round to the next, ms. In between it is still. */
const GLANCE_EVERY = 10000;

/** A small figure, in the control or in the open selector. Its canvas stays out of the page.
 * There it would be a layer of its own to the browser, and slow down the keys typed beside it. */
export function createFigure(picture: HTMLImageElement, theme: () => PixelTheme, place: number, lit: boolean) {
    const canvas = document.createElement("canvas");
    const screen = createScreen(canvas, { cols: SIDE + HEAD_COLS + SIDE, rows: ABOVE + HEAD_ROWS });
    let poses: readonly Pose[] = [];
    let dark = true;
    let timer = 0;
    /** What it can do is still to be shown, for which it has to be let. */
    let wanted = false;
    let calm = false;
    let acting = false;

    const put = (pose: Pose) => {
        const lines = drawPose(place, pose);
        screen.clear();
        screen.sprite(lit ? lines : quiet(lines, dark), 0, 0, getComputedStyle(picture).direction === "rtl");
        screen.show();
        picture.src = canvas.toDataURL();
    };
    const rest = () => put({});
    const reel = createReel((frame) => {
        if (frame < poses.length - 1) {
            put(poses[frame]);
            return true;
        }
        acting = false;
        if (!next()) rest();
        return false;
    });
    const play = (what: readonly Pose[]) => {
        poses = what;
        reel.play();
    };
    /** Does what it can do, if that is still to come. */
    function next() {
        if (!wanted || calm || reel.running) return false;
        wanted = false;
        acting = true;
        play(actOf(place));
        return true;
    }
    const look = () => { if (place === AUTO && !reel.running) play(GLANCE); };
    const stop = () => {
        reel.stop();
        acting = false;
        rest();
    };
    const paint = () => {
        const now = theme();
        dark = now.dark;
        screen.resize();
        picture.style.width = canvas.style.width;
        picture.style.height = canvas.style.height;
        screen.theme(now);
        if (!reel.running) rest();
    };
    return {
        /** Another level, with or without the hop from one to the other. */
        show(to: number, hop: boolean) {
            if (to === place) return;
            const poses = change(place, to);
            place = to;
            stop();
            if (hop) play(poses);
        },
        /** Full colour, or the quiet tones of a level that is not on. */
        light(on: boolean) {
            if (on === lit) return;
            lit = on;
            if (!reel.running) rest();
        },
        /** Shows what it can do, as soon as it has landed and may. */
        act() {
            wanted = true;
            next();
        },
        /** Something else has the attention. What it was doing comes again afterwards. */
        calm(on: boolean) {
            calm = on;
            if (on && acting) {
                stop();
                wanted = true;
            }
            next();
        },
        /** A reply runs: nothing moves but the robot dragon, which looks round now and then. */
        busy(on: boolean) {
            window.clearInterval(timer);
            if (!on) return;
            wanted = false;
            if (acting) stop();
            look();
            timer = window.setInterval(look, GLANCE_EVERY);
        },
        paint,
        destroy() {
            window.clearInterval(timer);
            reel.stop();
        },
    };
}

/** Four corners round a figure: the robot dragon has it in view. */
export function drawCorners(screen: Screen, x: number, y: number, width: number, height: number) {
    for (const [i, j] of [[0, 0], [1, 0], [2, 0], [0, 1], [0, 2]]) {
        for (const left of [x + i, x + width - 1 - i]) for (const top of [y + j, y + height - 1 - j]) screen.ink(left, top, "X");
    }
}

import { createReel, createRest, createScreen, type PixelTheme, type Screen } from "./effortPixels";
import { FACES, HEADS } from "./effortSprites";

/** Cells of the figure's place in the control. The rows reach above it, for a hop. */
export const HEAD_COLS = HEADS[0][0].length;
export const HEAD_ROWS = HEADS[0].length + 3;
/** Cells of one level's place among all five. */
export const FACE_COLS = 33;
const FACE_ROWS = FACES[0].length + 2;

/** All cells of a figure in one tone. */
const shape = (lines: readonly string[], tone: string) => lines.map((line) => line.replace(/[^.]/g, tone));
/** A level that is not on, or one that Auto leaves to the model: its figure in two quiet tones, dark lines and all. */
const quiet = (lines: readonly string[], dark: boolean) => lines.map((line) => line.replace(/[^.]/g, (tone) => (dark ? ("OD".includes(tone) ? "O" : "D") : "ODM".includes(tone) ? "X" : "H")));

/** Rows a figure stands above its floor, picture by picture: it jumps up to a higher level and drops down to a lower one. */
const UP = [0, 1, 3, 3, 1, -1, 0, 1, 0];
const DOWN = [0, 3, 1, -2, -1, 0];

function stand(screen: Screen, lines: readonly string[], middle: number, up: number, flip: boolean) {
    const width = lines[0].length;
    const x = Math.round(middle - width / 2);
    // Below its floor it is pressed together instead: the lowest rows are gone.
    screen.sprite(up < 0 ? lines.slice(0, up) : lines, flip ? screen.cols - x - width : x, screen.rows - lines.length - up, flip);
}

/** What the control shows: an age, and whether the model decides it on Auto, which draws it quietly. */
export interface Look { age: number; auto: boolean }

/** The figure in the control. Draws a still picture, and moves only while the level changes. */
export function createFigure(canvas: HTMLCanvasElement, picture: HTMLImageElement, theme: () => PixelTheme, look: Look) {
    const screen = createScreen(canvas, { cols: HEAD_COLS, rows: HEAD_ROWS });
    const shown = createRest(canvas, picture);
    let from = look;
    let to = look;
    const draw = (frame: number) => {
        const way = to.age > from.age || (to.age === from.age && from.auto) ? UP : DOWN;
        const calm = to.auto ? quiet(HEADS[to.age], theme().dark) : HEADS[to.age];
        const lines = frame === 0 ? shape(HEADS[from.age], "L") : frame === 1 ? shape(HEADS[to.age], "L") : calm;
        screen.clear();
        stand(screen, lines, screen.cols / 2, way[frame] ?? 0, getComputedStyle(canvas).direction === "rtl");
        screen.show();
        const more = frame < way.length - 1;
        if (more) shown.move();
        else shown.rest();
        return more;
    };
    const reel = createReel(draw);
    const paint = () => {
        screen.resize();
        screen.theme(theme());
        if (!reel.running) draw(Infinity);
    };
    return {
        show(next: Look, still: boolean) {
            if (next.age === to.age && next.auto === to.auto) return;
            [from, to] = [to, next];
            reel.stop();
            paint();
            if (!still) reel.play();
        },
        paint,
        destroy: () => reel.stop(),
    };
}

/** All five side by side, the chosen one in full colour and `up` cells off the floor. */
export function drawLineup(canvas: HTMLCanvasElement, theme: PixelTheme, chosen: number, up: number) {
    const screen = createScreen(canvas, { cols: FACE_COLS * 5, rows: FACE_ROWS });
    const flip = getComputedStyle(canvas).direction === "rtl";
    screen.resize();
    screen.theme(theme);
    FACES.forEach((lines, level) => stand(screen, level === chosen ? lines : quiet(lines, theme.dark), (level + 0.5) * FACE_COLS, level === chosen ? up : 0, flip));
    screen.show();
}

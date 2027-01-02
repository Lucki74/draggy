import { robotHead } from "./effortRobot";
import { HEADS } from "./effortSprites";
import { AUTO } from "./effortStory";

/** Cells of a small figure, and the room round it for a hop, a tail, a wing or a flame. */
export const HEAD_COLS = HEADS[0][0].length;
export const HEAD_ROWS = HEADS[0].length;
export const SIDE = 4;
export const ABOVE = 3;

/** Something drawn behind or before the head, from its upper left corner. "_" wipes a cell of the head. */
interface Extra { x: number; y: number; lines: readonly string[]; behind?: boolean }

/** One picture of a figure. Without anything it stands still. */
export interface Pose {
    /** Another head than the one it has at rest. */
    head?: readonly string[];
    /** Cells off the floor; below zero it is pressed into it. */
    up?: number;
    right?: number;
    /** Cells the top leans over to the right while the foot stays. */
    lean?: number;
    extras?: readonly Extra[];
    /** All of it in one light tone, the moment it turns into something else. */
    flash?: boolean;
}

/** The small figure of a place: one of the five ages, or the robot dragon for Auto. */
export const headOf = (place: number) => (place === AUTO ? robotHead() : HEADS[place]);

/** The cells of a pose, room round it and all. */
export function drawPose(place: number, { head = headOf(place), up = 0, right = 0, lean = 0, extras = [], flash }: Pose): string[] {
    const cells = Array.from({ length: ABOVE + HEAD_ROWS }, () => Array<string>(SIDE + HEAD_COLS + SIDE).fill("."));
    const lay = (lines: readonly string[], x: number, y: number, tilt: number) => lines.forEach((line, j) => {
        const over = Math.round((tilt * (lines.length - 1 - j)) / (lines.length - 1 || 1));
        [...line].forEach((tone, i) => {
            const row = cells[ABOVE + y + j];
            if (tone !== "." && row && SIDE + x + i + over in row) row[SIDE + x + i + over] = tone === "_" ? "." : flash ? "L" : tone;
        });
    });
    for (const extra of extras) if (extra.behind) lay(extra.lines, extra.x, extra.y, 0);
    lay(head, right, -up, lean);
    for (const extra of extras) if (!extra.behind) lay(extra.lines, extra.x, extra.y, 0);
    return cells.map((row) => row.join(""));
}

/** `count` pictures of the same pose. */
const hold = (count: number, pose: Pose) => Array<Pose>(count).fill(pose);

/** A head with some of its cells replaced. */
function change(lines: readonly string[], ...parts: [x: number, y: number, lines: readonly string[]][]): string[] {
    const out = lines.map((line) => [...line]);
    for (const [x, y, part] of parts) part.forEach((line, j) => [...line].forEach((tone, i) => { if (tone !== ".") out[y + j][x + i] = tone; }));
    return out.map((line) => line.join(""));
}

/** Asleep: it rocks to both sides, settles and snores. */
const Z = ["XXXX", "..X.", ".X..", "XXXX"];
const EGG: readonly Pose[] = [
    ...[2, 4, 4, 1, -2, -4, -4, -1, 2, 2, 0, -1].map((lean) => ({ lean })),
    { extras: [{ x: 19, y: 4, lines: ["X"] }] },
    ...hold(2, { extras: [{ x: 20, y: 0, lines: Z }] }),
    ...hold(2, { extras: [{ x: 22, y: -3, lines: Z }] }),
    {},
];

/** Hides in its shell, peeps over the rim to both sides and comes up again. */
const HATCHLING: readonly Pose[] = (() => {
    const [full, rim] = [HEADS[1], 12];
    const shell = [".XX...OXXO..OXXO..OXX...", ...full.slice(rim + 1)];
    const neck = "....OMBBBBBBBBBBBBBO....";
    const eyes = (glint: number) => [[8, 7], [15, 7]].map(([x, y]): [number, number, string[]] => [x, y, ["OOO", glint < 0 ? "YOO" : glint ? "OOY" : "OYO", "OOO", "OOO"]]);
    const shut: [number, number, string[]][] = [[8, 7, ["BBB", "BBB", "OOO", "BBB"]], [15, 7, ["BBB", "BBB", "OOO", "BBB"]]];
    /** The head `down` cells lower, behind the shell. */
    const sunk = (down: number, face = full): Pose => ({
        head: [...Array.from({ length: rim + 1 }, (_, y) => (y < down ? ".".repeat(HEAD_COLS) : y - down < rim ? face[y - down] : neck)), ...Array<string>(HEAD_ROWS - rim - 1).fill(".".repeat(HEAD_COLS))],
        extras: [{ x: 0, y: rim, lines: shell }],
    });
    return [sunk(4), sunk(8), ...hold(3, sunk(10)), sunk(6), ...hold(2, sunk(3, change(full, ...eyes(-1)))), sunk(3, change(full, ...eyes(0))), ...hold(3, sunk(3, change(full, ...eyes(1)))), sunk(3, change(full, ...shut)), sunk(1), { up: 2 }, { up: 1 }, {}];
})();

/** Blinks, then wags its tail with happy eyes. */
const BABY: readonly Pose[] = (() => {
    const eyes = (lines: string[]) => change(HEADS[2], [6, 8, lines], [14, 8, lines]);
    const shut = eyes(["BBB", "BBB", "OOO", "BBB"]);
    const glad = eyes(["BBB", "BOB", "OBO", "BBB"]);
    const high = { x: -4, y: 7, behind: true, lines: [".OO....", "OLLO...", "OLBO...", ".OBMO..", ".OBMO..", "..OBMO.", "..OMMMO", "...OMMM", "....OMM"] };
    const low = { x: -4, y: 11, behind: true, lines: [".OO....", "OLLOO..", "OLBBMO.", ".OOBMMO", "...OMMM", "....OMM"] };
    return [{ head: shut }, { head: shut }, {}, { extras: [low] }, ...[0, 1, 2, 3].flatMap(() => [{ head: glad, right: 1, up: 1, extras: [high] }, { head: glad, extras: [low] }]), { head: glad, extras: [low] }, { extras: [{ ...low, x: -3, y: 13 }] }, {}];
})();

/** Opens its wings behind its back and shakes them. */
const YOUNG: readonly Pose[] = (() => {
    const high = { x: -4, y: -3, behind: true, lines: ["..OO........", ".OLLO.......", ".OLBLO......", "OLBMBLO.....", "OLBMMBLO....", "OBMDMMBLO...", "OBMDDMMBLO..", ".OMDODMMBLO.", ".OMO.ODMMBLO", "..O...ODMMBO", ".......OOMMO", ".........OOO"] };
    const low = { x: -4, y: 3, behind: true, lines: [".OOO........", "OLLLOOO.....", "OBMBLLLOO...", "OBMDMMBBLLO.", ".OMDDMMMMBLO", ".OMOODDMMMBO", "..O..OODMMMO", ".......OOOO."] };
    const half = { x: -1, y: 5, behind: true, lines: [".OOO....", "OLLLOO..", "OBMBBLO.", ".ODMMMLO", "..OOOOO."] };
    const beat = [{ right: 1, up: 1, extras: [high] }, { right: 1, extras: [low] }];
    return [{ up: -1 }, { right: 1, extras: [half] }, ...beat, ...beat, ...beat, ...beat, { right: 1, up: 1, extras: [high] }, { right: 1, extras: [high] }, { right: 1, extras: [half] }, { up: -1 }, {}];
})();

/** Draws back, puffs a flame and lets off a little smoke. */
const DRAGON: readonly Pose[] = (() => {
    const fire = (x: number, y: number, lines: string[]): Pose => ({ right: -4, extras: [{ x, y, lines }] });
    const small = fire(17, 13, [".LL.", "XYXL", ".LB."]);
    const middle = fire(15, 11, ["...BLB...", ".BLXXLB..", "LXYYYXXLB", "XYYYYYXLB", ".BLXXLB..", "...BB...."]);
    const large = fire(14, 9, [".....B.....", "...BBLBB...", "..BLXXXLB..", ".LXXYYYXLB.", "XYYYYYYYXLB", "XYYYYYYXXLB", ".LXXYYXXLB.", "..BLXXLLB..", "....BBB...."]);
    const wide = fire(14, 8, [".....BLB...", "...BBLLLB..", "..BLXXXXLB.", ".LXXYYYXXLB", "XYYYYYYYYXL", "XYYYYYYYXLB", ".LXXYYYXLB.", "..BLXXXLB..", "...BBLBB..."]);
    return [
        { right: -1 }, ...hold(3, { right: -3, up: 1 }), small, middle, large, wide, large, wide, large, middle, small,
        { right: -3, extras: [{ x: 21, y: 9, lines: [".DD.", "DMMD", ".DD."] }] }, { right: -2, extras: [{ x: 22, y: 5, lines: [".DD", "DMD", "DD."] }] }, { right: -1, extras: [{ x: 24, y: 1, lines: ["D.", ".D"] }] }, {},
    ];
})();

/** Looks along the row and nods: it has chosen. */
const ROBOT: readonly Pose[] = [
    ...[-1, -2, -2, -2, 0, 1, 2, 2, 2, 1].map((right) => ({ head: robotHead(right) })),
    ...[1, -2, -3, 0, -2, -3, -1, 0].map((up) => ({ head: robotHead(0, true), up })),
    {},
];

/** What the figure of each place does when it is chosen or the pointer comes to it.
 * 1 to 1.5 seconds, and the last picture is the one at rest. */
export const actOf = (place: number) => (place === AUTO ? ROBOT : [EGG, HATCHLING, BABY, YOUNG, DRAGON][place]);

/** The robot dragon looks round during a reply. */
export const GLANCE: readonly Pose[] = [...[-1, -2, -2, -2, -2, -2, -1, 0, 1, 2, 2, 2, 2, 2, 1].map((right) => ({ head: robotHead(right) })), {}];

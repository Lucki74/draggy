import hatchling from "../assets/effort-hatchling.webp?url";
import baby from "../assets/effort-baby.webp?url";
import young from "../assets/effort-young.webp?url";
import dragon from "../assets/effort-dragon.webp?url";
import robot from "../assets/effort-robot.webp?url";

/** The animal's films. One grey picture each, without loss: pictures side by side, tone n of the seven stored as the grey n x 36.
 * `stand` and `ground` are the column and the row its foot stands on; no `ground` for the dragon, which hangs in the air. */
export const EFFORT_FILMS = {
    films: {
        hatchling: { url: hatchling, cols: 200, rows: 84, across: 8, stand: 80, ground: 80 },
        baby: { url: baby, cols: 200, rows: 84, across: 8, stand: 80, ground: 80 },
        young: { url: young, cols: 200, rows: 84, across: 8, stand: 80, ground: 80 },
        dragon: { url: dragon, cols: 480, rows: 126, across: 8, stand: 281, ground: null },
        robot: { url: robot, cols: 200, rows: 84, across: 8, stand: 80, ground: 80 },
    },
    parts: {
        hatch: { film: "hatchling", start: 0, count: 13 },
        out: { film: "hatchling", start: 13, count: 22 },
        burst: { film: "hatchling", start: 35, count: 11 },
        climb: { film: "hatchling", start: 46, count: 9 },
        blink: { film: "hatchling", start: 55, count: 8 },
        close: { film: "hatchling", start: 63, count: 37 },
        play: { film: "baby", start: 0, count: 36 },
        grow: { film: "baby", start: 36, count: 9 },
        yawn: { film: "baby", start: 45, count: 14 },
        roar: { film: "young", start: 0, count: 40 },
        snort: { film: "young", start: 40, count: 14 },
        become: { film: "dragon", start: 0, count: 12 },
        dragon: { film: "dragon", start: 12, count: 38 },
        dragonShort: { film: "dragon", start: 50, count: 26 },
        wake: { film: "robot", start: 0, count: 6 },
        look: { film: "robot", start: 6, count: 10 },
        nod: { film: "robot", start: 16, count: 16 },
    },
} as const;
export type FilmName = keyof typeof EFFORT_FILMS.films;
export type FilmPart = keyof typeof EFFORT_FILMS.parts;

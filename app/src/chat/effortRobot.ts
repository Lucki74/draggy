/** The robot dragon that stands for Auto: the same animal as a machine, with its eyes on a dark screen. Letters as in effortSprites. */

const HEAD: readonly string[] = [
    "OOO.......OOO...........",
    "OXXO......OXXO..........",
    "OXXLO.....OXXLO.........",
    ".OMMMO.....OMMMO........",
    ".OLLLLO....OLLLLO.......",
    "..OLLLLOOOOOLLLLOO......",
    "..OOLLLOBBBBOLLLOLO.....",
    ".OMMOOOBBBBBBOOOBLLO....",
    ".OMBBBBBBBBBBBBBBBBO....",
    ".OMBOOOOOOOOOOOOOOBO....",
    "OOOOOODOOOOOOOOOOOOOO...",
    "OLLOODOOOOOOOOOOOOOLLO..",
    "OLXOOOOOOOOOOOOOOOOBBBO.",
    "OLLOOOOOOOOOOOOOOOOBOBBO",
    "OOOOOOOOOOOOOOOOOOOBBBBO",
    ".OMBOOOOOOOOOOOOOOBBBBBO",
    ".OMOBBBBBBBBBBBBBBBBBBO.",
    "..OMOOOOOOOOOOOOOOOOOOO.",
    "..ODMLMMMLMMMLMMMLMMMO..",
    "...OOOOOOOOOOOOOOOOOO...",
];

/** One eye, and the place of the left and the right one while it looks straight ahead. Glad, it is an arch. */
const EYES = { open: { shape: ["XX", "YY", "YY", "YY"], x: [7, 14], y: 11 }, glad: { shape: [".YY.", "Y..Y"], x: [6, 13], y: 12 } };

/** The head with its eyes lit, which look `right` cells away from the middle. */
export function robotHead(right = 0, glad = false): string[] {
    const eye = EYES[glad ? "glad" : "open"];
    return HEAD.map((line, y) => {
        const row = eye.shape[y - eye.y];
        if (!row) return line;
        return [...line].map((tone, i) => eye.x.map((x) => row[i - x - right]).find((lit) => lit && lit !== ".") ?? tone).join("");
    });
}

import { EFFORT_FILMS, type FilmName, type FilmPart } from "./effortFilms";

/** The place of Auto, where the model decides: the robot dragon, one below Off. */
export const AUTO = -1;
const MAX = 4;

/** The five ages beside the robot dragon while it chooses. */
export interface Row {
    /** How many of them have come up. */
    shown: number;
    /** The one it looks at, half way between two while it turns to the next. Null before it looks. */
    at: number | null;
    /** Pictures since it made its choice. */
    chosen: number | null;
}

/** One picture: which film, which one of it, and the level the animal has there. */
export interface Shot { film: FilmName; picture: number; level: number; row?: Row }

/** The pictures of a part. `every` 2 takes every second one, always with the last; `back` runs them from the end. */
function part(name: FilmPart, level: number, { every = 1, back = false, first = 0, last = Infinity } = {}): Shot[] {
    const { film, start, count } = EFFORT_FILMS.parts[name];
    const all = Array.from({ length: Math.min(count, last) - first }, (_, i) => ({ film, picture: start + first + i, level }));
    const taken = all.filter((_, i) => i === all.length - 1 || i % every === 0);
    return back ? taken.reverse() : taken;
}

/** The robot dragon wakes up, looks along all five ages, goes back to `best` and nods at it. */
function choose(best: number): Shot[] {
    const looks = part("look", AUTO);
    const look = (level: number, beat: number, at = level): Shot => ({ ...looks[level * 2 + (beat % 2)], row: { shown: 5, at, chosen: null } });
    const along = [0, 1, 2, 3, MAX].flatMap((level) => [look(level, 0, Math.max(0, level - 0.5)), look(level, 0), look(level, 1)]);
    const back = Array.from({ length: MAX - best }, (_, i) => MAX - 1 - i).flatMap((level) => [look(level, 0, level + 0.5), look(level, 1)]);
    return [
        ...part("wake", AUTO).map((shot, i) => ({ ...shot, row: { shown: i, at: null, chosen: null } })),
        ...along,
        ...back,
        ...part("nod", AUTO).map((shot, chosen) => ({ ...shot, row: { shown: 5, at: best, chosen } })),
    ];
}

/** What happens between two levels. The animal grows or shrinks through every age on the way, faster when the way is long,
 * and then does what its new age can do. On Auto the robot dragon chooses among them: `best` is the one it nods at. */
export function effortStory(from: number, to: number, { long = true, best = 2 } = {}): Shot[] {
    if (to === AUTO) return choose(best);
    // The robot dragon turns into the new age at once, at the start of what that age does.
    if (from === AUTO) from = [0, 0, 2, 3, 3][to];
    const every = Math.abs(to - from) > 1 ? 2 : 1;
    const out: Shot[] = [];
    if (to >= from) {
        if (from === 0 && to > 0) out.push(...(to === 1 ? part("hatch", 0) : part("burst", 0)));
        if (from < 2 && to > 1) out.push(...part("climb", 1, { every }));
        if (from < 3 && to > 2) out.push(...part("grow", 2, { every }));
        if (to === MAX) out.push(...part("become", 3, { every }));
        return [...out, ...part((["close", "out", "play", "roar", long ? "dragon" : "dragonShort"] as const)[to], to)];
    }
    if (from === MAX) out.push(...part("become", 3, { every, back: true }));
    if (from > 2 && to < 3) out.push(...part("grow", 2, { every, back: true }));
    if (from > 1 && to < 2) out.push(...part("climb", 1, { every, back: true }));
    return [...out, ...part((["close", "blink", "yawn", "snort"] as const)[to], to)];
}

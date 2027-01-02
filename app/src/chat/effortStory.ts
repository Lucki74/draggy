import { EFFORT_FILMS, type FilmName, type FilmPart } from "./effortFilms";

/** One picture: which film, which one of it, and the level the animal has there. */
export interface Shot { film: FilmName; picture: number; level: number }

const MAX = 4;

/** The pictures of a part. `every` 2 takes every second one, always with the last; `back` runs them from the end. */
function part(name: FilmPart, level: number, { every = 1, back = false, first = 0, last = Infinity } = {}): Shot[] {
    const { film, start, count } = EFFORT_FILMS.parts[name];
    const all = Array.from({ length: Math.min(count, last) - first }, (_, i) => ({ film, picture: start + first + i, level }));
    const taken = all.filter((_, i) => i === all.length - 1 || i % every === 0);
    return back ? taken.reverse() : taken;
}

/** What happens between two levels. The animal grows or shrinks through every age on the way, faster when the way is long,
 * and then does what its new age can do. */
export function effortStory(from: number, to: number, long = true): Shot[] {
    const every = Math.abs(to - from) > 1 ? 2 : 1;
    const out: Shot[] = [];
    if (to > from) {
        if (from === 0) out.push(...(to === 1 ? part("hatch", 0) : part("burst", 0)));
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

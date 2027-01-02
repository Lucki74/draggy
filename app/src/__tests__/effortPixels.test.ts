import { describe, expect, it } from "vitest";
import { ACCENTS } from "../app/accent";
import { contrast, toRgb } from "../app/color";
import { EFFORT_FILMS } from "../chat/effortFilms";
import { hush, ramp, TONES } from "../chat/effortPixels";
import { FACES, HEADS } from "../chat/effortSprites";
import { effortStory } from "../chat/effortStory";

const LEVELS = [0, 1, 2, 3, 4];
const CHANGES = LEVELS.flatMap((from) => LEVELS.filter((to) => to !== from).map((to) => [from, to] as const));

describe("pixel effects of the thinking level", () => {
    it.each(ACCENTS)("keeps text on top of any $id tone readable", ({ color }) => {
        for (const [dark, text, surface] of [[true, "#a6abb2", "#15171a"], [false, "#565b62", "#ffffff"]] as const) {
            for (const wanted of [4.5, 6]) {
                for (const tone of ramp(toRgb(color), dark)) expect(contrast(hush(tone, toRgb(text), toRgb(surface), wanted), toRgb(text))).toBeGreaterThanOrEqual(wanted);
            }
        }
    });

    it.each([["control", HEADS], ["row of five", FACES]] as const)("has five figures of one size for the %s, in the agreed tones", (_name, figures) => {
        expect(figures).toHaveLength(5);
        expect(new Set(figures.map((lines) => lines.length)).size).toBe(1);
        expect(new Set(figures.flatMap((lines) => lines.map((line) => line.length))).size).toBe(1);
        expect(figures.flat().join("").replace(new RegExp(`[${TONES}.]`, "g"), "")).toBe("");
        expect(new Set(figures.map((lines) => lines.join())).size).toBe(5);
    });

    it.each(CHANGES)("tells the way from level %i to %i without a gap", (from, to) => {
        const shots = effortStory(from, to);
        expect(shots.at(-1)!.level).toBe(to);
        for (const { film, picture } of shots) {
            const last = Math.max(...Object.values(EFFORT_FILMS.parts).filter((part) => part.film === film).map((part) => part.start + part.count));
            expect(picture).toBeGreaterThanOrEqual(0);
            expect(picture).toBeLessThan(last);
        }
        // Every age on the way is passed, in order.
        const ages = shots.map((shot) => shot.level).filter((level, i, all) => level !== all[i - 1]);
        expect(ages).toEqual([...ages].sort((a, b) => (to > from ? a - b : b - a)));
        expect(shots.length / 12).toBeLessThan(from === 4 || to === 4 ? 7 : 6);
    });

    it("runs through the ages faster when the way is long", () => {
        const before = (from: number) => effortStory(from, 4).findIndex((shot) => shot.level === 4);
        expect(before(0)).toBeLessThan(2.5 * 12);
    });
});

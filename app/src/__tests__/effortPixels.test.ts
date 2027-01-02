import { describe, expect, it } from "vitest";
import { ACCENTS } from "../app/accent";
import { contrast, toRgb } from "../app/color";
import { ABOVE, actOf, drawPose, GLANCE, HEAD_COLS, headOf, SIDE } from "../chat/effortActs";
import { EFFORT_FILMS } from "../chat/effortFilms";
import { hush, ramp, TONES } from "../chat/effortPixels";
import { AUTO, effortStory } from "../chat/effortStory";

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

    it("has five ages and the robot dragon in one size, in the agreed tones", () => {
        const figures = [AUTO, ...LEVELS].map(headOf);
        expect(figures).toHaveLength(6);
        expect(new Set(figures.map((lines) => lines.length)).size).toBe(1);
        expect(new Set(figures.flatMap((lines) => lines.map((line) => line.length))).size).toBe(1);
        expect(figures.flat().join("").replace(new RegExp(`[${TONES}.]`, "g"), "")).toBe("");
        expect(new Set(figures.map((lines) => lines.join())).size).toBe(6);
    });

    it.each([AUTO, ...LEVELS])("lets the figure of place %i do something of its own for 1 to 1.6 seconds and ends at rest", (place) => {
        const rest = drawPose(place, {});
        const pictures = actOf(place).map((pose) => drawPose(place, pose));
        expect(pictures.length / 12).toBeGreaterThanOrEqual(1);
        expect(pictures.length / 12).toBeLessThanOrEqual(1.6);
        expect(new Set(pictures.map(String)).size).toBeGreaterThan(4);
        expect(pictures.at(-1)).toEqual(rest);
        for (const lines of pictures) {
            expect([lines.length, ...new Set(lines.map((line) => line.length))]).toEqual([rest.length, rest[0].length]);
            expect(lines.join("").replace(new RegExp(`[${TONES}.]`, "g"), "")).toBe("");
        }
    });

    it.each([AUTO, ...LEVELS])("keeps the figure of place %i off its own name, also where the message box is narrow", (place) => {
        // The name begins 1.5 cells after the head there, and five cells below its top.
        for (const pose of actOf(place)) {
            for (const line of drawPose(place, pose).slice(ABOVE + 5)) expect(line.slice(SIDE + HEAD_COLS + 1)).toMatch(/^\.*$/);
        }
    });

    it("moves only the robot dragon's eyes when it looks round", () => {
        const pictures = GLANCE.map((pose) => drawPose(AUTO, pose));
        expect(pictures.at(-1)).toEqual(drawPose(AUTO, {}));
        const moved = pictures.flatMap((lines) => lines.flatMap((line, y) => (line === pictures.at(-1)![y] ? [] : [y])));
        expect(new Set(moved).size).toBe(4);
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

    it.each(LEVELS)("lets the robot dragon look at all five ages and nod at level %i", (best) => {
        const shots = effortStory(4, AUTO, { best });
        const looked = shots.map(({ row }) => row!).filter((row) => row.chosen === null && Number.isInteger(row.at)).map((row) => row.at);
        expect(new Set(looked)).toEqual(new Set(LEVELS));
        expect(shots.filter(({ row }) => row!.chosen !== null).every(({ row }) => row!.at === best)).toBe(true);
        expect(shots.at(-1)!.row!.chosen).toBeGreaterThan(8);
        expect(shots.length / 12).toBeLessThan(5);
    });

    it.each(LEVELS)("turns the robot dragon into level %i without passing ages above it", (to) => {
        const levels = effortStory(AUTO, to).map((shot) => shot.level);
        expect(levels.at(-1)).toBe(to);
        expect(Math.max(...levels)).toBe(to);
        expect(levels).not.toContain(AUTO);
    });

    it("runs through the ages faster when the way is long", () => {
        const before = (from: number) => effortStory(from, 4).findIndex((shot) => shot.level === 4);
        expect(before(0)).toBeLessThan(2.5 * 12);
    });
});

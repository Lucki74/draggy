// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import type { EffortLevel } from "../types";

const play = vi.fn();
const destroy = vi.fn();
vi.mock("../chat/effortStage", () => ({ createEffortStage: () => ({ play, resize() {}, destroy }) }));

const { EffortBackdropPixel } = await import("../chat/EffortBackdropPixel");
const { effortAge } = await import("../chat/useEffortLevel");
const { ComposerPreview } = await import("../ui/gallery/ComposerPreview");
const { createEffortStage } = await vi.importActual<typeof import("../chat/effortStage")>("../chat/effortStage");

const stubMotion = (reduce: boolean) => {
    window.matchMedia = ((query: string) => ({ matches: reduce && query.includes("reduce"), addEventListener() {}, removeEventListener() {} })) as unknown as typeof window.matchMedia;
};

beforeEach(() => {
    play.mockClear();
    destroy.mockClear();
    stubMotion(false);
});
afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
});

function mount(level: EffortLevel, quiet = false, autoAge = 0) {
    const box = (now: EffortLevel, again: number, auto = autoAge) => <form><EffortBackdropPixel level={now} age={effortAge({ value: now, endpointDefault: ["none", "low", "medium", "high", "max"][auto] })} again={again} quiet={quiet} /></form>;
    const view = render(box(level, 0));
    return { set: (next: EffortLevel, again = 0, auto?: number) => view.rerender(box(next, again, auto)), unmount: view.unmount };
}
const changes = () => play.mock.calls.map(([from, to]) => [from, to]);

describe("the scenes in the message box", () => {
    it("plays every change, and nothing for a saved level", () => {
        const { set } = mount("max");
        expect(play).not.toHaveBeenCalled();
        set("low");
        set("high");
        expect(changes()).toEqual([[4, 1], [1, 3]]);
    });

    it("plays the level that is on once more when it is picked again", () => {
        const { set } = mount("max");
        set("max", 1);
        set("max", 1);
        expect(changes()).toEqual([[4, 4]]);
    });

    it("grows from the age Auto shows, and shows the whole scene of a level at that age", () => {
        const { set } = mount("auto", false, 3);
        set("max");
        set("auto");
        set("high");
        expect(changes()).toEqual([[3, 4], [4, 3], [3, 3]]);
    });

    it("plays nothing between Auto and Off, nor when only what is known of the model changes", () => {
        const { set } = mount("auto");
        set("auto", 0, 2);
        set("auto", 0, 0);
        set("off");
        expect(play).not.toHaveBeenCalled();
    });

    it("stays still for a model that can't think and under reduced motion", () => {
        mount("low", true).set("max");
        stubMotion(true);
        mount("low").set("max", 1);
        expect(play).not.toHaveBeenCalled();
    });

    it("stops with the box", () => {
        mount("low").unmount();
        expect(destroy).toHaveBeenCalled();
    });

    it("plays when Ctrl+Shift+E steps into Max", () => {
        render(<ComposerPreview effort="high" />);
        fireEvent.keyDown(window, { key: "E", ctrlKey: true, shiftKey: true });
        expect(changes()).toEqual([[3, 4]]);
    });

    it("gives up quietly when a film can't be loaded", async () => {
        const frames: FrameRequestCallback[] = [];
        vi.spyOn(window, "requestAnimationFrame").mockImplementation((frame) => frames.push(frame));
        const load = vi.fn(() => Promise.reject(new Error("no such film")));
        vi.stubGlobal("Image", class { src = ""; decode = load; });
        const box = document.createElement("form").appendChild(document.createElement("div"));
        const canvas = box.appendChild(document.createElement("canvas"));
        const stage = createEffortStage(canvas, () => ({ base: "#D55E00", dark: true, text: "#a6abb2", surface: "#15171a", calm: [] }));
        stage.play(0, 4, { x: 10, y: 10 }, 200);
        await vi.waitFor(() => expect(load).toHaveBeenCalled());
        expect(canvas.hidden).toBe(false);
        await new Promise((done) => setTimeout(done));
        let now = performance.now();
        for (let i = 0; frames.length && i < 50; i++) frames.shift()!((now += 100));
        expect(frames).toEqual([]);
        // An empty canvas would still slow down typing.
        expect(canvas.hidden).toBe(true);
        stage.destroy();
        vi.unstubAllGlobals();
    });

    it("does nothing where there is no 2D canvas", () => {
        vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
        const form = document.createElement("form");
        const canvas = form.appendChild(document.createElement("div")).appendChild(document.createElement("canvas"));
        const stage = createEffortStage(canvas, () => ({ base: "#D55E00", dark: true, text: "#a6abb2", surface: "#15171a", calm: [] }));
        expect(() => stage.play(0, 4, { x: 10, y: 10 }, 200)).not.toThrow();
        stage.destroy();
    });
});

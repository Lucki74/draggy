// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ModelInfo } from "../llama";
import type { EffortLevel } from "../types";

const play = vi.fn();
const leave = vi.fn();
const destroy = vi.fn();
/** Tells the page that a scene begins or is over, as the real stage does. */
let onPlay: (playing: boolean) => void = () => {};
vi.mock("../chat/effortStage", () => ({ createEffortStage: (...args: [unknown, unknown, typeof onPlay]) => ((onPlay = args[2]), { play, leave, resize() {}, destroy }) }));

const { EffortBackdropPixel } = await import("../chat/EffortBackdropPixel");
const { ComposerPreview } = await import("../ui/gallery/ComposerPreview");
const { createEffortStage } = await vi.importActual<typeof import("../chat/effortStage")>("../chat/effortStage");

const stubMotion = (reduce: boolean) => {
    window.matchMedia = ((query: string) => ({ matches: reduce && query.includes("reduce"), addEventListener() {}, removeEventListener() {} })) as unknown as typeof window.matchMedia;
};

beforeEach(() => {
    play.mockClear();
    leave.mockClear();
    destroy.mockClear();
    stubMotion(false);
});
afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
});

function mount(level: EffortLevel, quiet = false, known: number | null = null) {
    const box = (now: EffortLevel, again: number, auto = known) => <form><EffortBackdropPixel level={now} known={auto} again={again} quiet={quiet} /></form>;
    const view = render(box(level, 0));
    return { set: (next: EffortLevel, again = 0, auto?: number) => view.rerender(box(next, again, auto)), unmount: view.unmount };
}
/** A box this many px wide, as jsdom has no layout of its own. */
const wide = (px: number) => vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(px);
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

    it("waits while the selector is open, then plays the way from the first level to the last", () => {
        const box = (level: EffortLevel, hold: boolean) => <form><EffortBackdropPixel level={level} known={null} again={0} quiet={false} hold={hold} /></form>;
        const { rerender } = render(box("off", true));
        for (const level of ["low", "medium", "high"] as const) rerender(box(level, true));
        expect(play).not.toHaveBeenCalled();
        rerender(box("high", false));
        expect(changes()).toEqual([[0, 3]]);
    });

    it("gives Auto a scene of its own, in which the robot dragon nods at the level the model is known to take", () => {
        wide(720);
        const { set } = mount("max", false, 3);
        set("auto");
        set("off");
        expect(changes()).toEqual([[4, -1], [-1, 0]]);
        expect(play.mock.calls[0][4]).toBe(3);
    });

    it("lets it nod at another level each time, but never at Off, where nobody knows the model's own", () => {
        wide(720);
        const { set } = mount("auto");
        for (const again of [1, 2, 3]) set("auto", again);
        expect(new Set(play.mock.calls.map((call) => call[4]))).toEqual(new Set([1, 2, 3]));
    });

    it("plays nothing when only what is known of the model changes", () => {
        wide(720);
        mount("auto").set("auto", 0, 2);
        expect(play).not.toHaveBeenCalled();
    });

    it("sends the last scene away and plays none for Auto where there is no room for the robot dragon", () => {
        wide(100);
        mount("max").set("auto");
        expect(play).not.toHaveBeenCalled();
        expect(leave).toHaveBeenCalledOnce();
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

    it("holds the scene back in the message box until the selector is closed", () => {
        render(<ComposerPreview effort="low" />);
        const control = screen.getByTestId("effort-gauge");
        fireEvent.pointerDown(control, { button: 0, pointerId: 1 });
        fireEvent.pointerUp(window, { pointerId: 1, clientY: 100 });
        fireEvent.keyDown(control, { key: "ArrowUp" });
        fireEvent.keyDown(control, { key: "ArrowUp" });
        expect(play).not.toHaveBeenCalled();
        fireEvent.keyDown(control, { key: "Enter" });
        expect(changes()).toEqual([[1, 3]]);
    });

    it("lets the robot dragon nod at the level the model in the message box is known to take", () => {
        wide(720);
        render(<ComposerPreview effort="low" modelInfo={{ defaultEffort: "max" } as ModelInfo} />);
        fireEvent.keyDown(screen.getByTestId("effort-gauge"), { key: "Home" });
        expect(play.mock.calls[0][4]).toBe(4);
    });

    it("keeps the small figure in the message box still until the scene is over", () => {
        const frames: FrameRequestCallback[] = [];
        vi.spyOn(window, "requestAnimationFrame").mockImplementation((frame) => frames.push(frame));
        render(<ComposerPreview effort="low" />);
        fireEvent.keyDown(screen.getByTestId("effort-gauge"), { key: "ArrowUp" });
        act(() => onPlay(true));
        let now = performance.now();
        for (let i = 0; frames.length && i < 50; i++) frames.shift()!((now += 100));
        expect(frames).toEqual([]);
        act(() => onPlay(false));
        expect(frames).toHaveLength(1);
    });

    it("gives up quietly when a film can't be loaded", async () => {
        const frames: FrameRequestCallback[] = [];
        vi.spyOn(window, "requestAnimationFrame").mockImplementation((frame) => frames.push(frame));
        const load = vi.fn(() => Promise.reject(new Error("no such film")));
        vi.stubGlobal("Image", class { src = ""; decode = load; });
        const heard = vi.fn();
        const box = document.createElement("form").appendChild(document.createElement("div"));
        const canvas = box.appendChild(document.createElement("canvas"));
        const stage = createEffortStage(canvas, () => ({ base: "#D55E00", dark: true, text: "#a6abb2", surface: "#15171a", calm: [] }), heard);
        stage.play(0, 4, { x: 10, y: 10 }, 200);
        expect(heard.mock.calls).toEqual([[true]]);
        await vi.waitFor(() => expect(load).toHaveBeenCalled());
        expect(canvas.hidden).toBe(false);
        await new Promise((done) => setTimeout(done));
        let now = performance.now();
        for (let i = 0; frames.length && i < 50; i++) frames.shift()!((now += 100));
        expect(frames).toEqual([]);
        // An empty canvas would still slow down typing.
        expect(canvas.hidden).toBe(true);
        expect(heard.mock.calls).toEqual([[true], [false]]);
        stage.destroy();
        vi.unstubAllGlobals();
    });

    it("does nothing where there is no 2D canvas", () => {
        vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
        const form = document.createElement("form");
        const canvas = form.appendChild(document.createElement("div")).appendChild(document.createElement("canvas"));
        const stage = createEffortStage(canvas, () => ({ base: "#D55E00", dark: true, text: "#a6abb2", surface: "#15171a", calm: [] }), () => {});
        expect(() => stage.play(0, 4, { x: 10, y: 10 }, 200)).not.toThrow();
        stage.destroy();
    });
});

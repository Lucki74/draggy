// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { EffortPixelControl } from "../chat/EffortPixelControl";
import { autoLevel, placeOf, type EffortControlProps } from "../chat/useEffortLevel";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";
import { translations } from "../translations";
import type { EffortLevel } from "../types";

const t = (key: string) => translations.en[key] || key;
afterEach(cleanup);

interface Options { value?: EffortLevel; sent?: EffortLevel; mode?: "chat" | "code"; allowMaxInChat?: boolean; unavailable?: string; onEnableThinking?: (level: EffortLevel) => void; dir?: "rtl"; known?: Partial<EffortControlProps> }

function setup({ value = "medium", sent, mode = "code", allowMaxInChat = true, unavailable, onEnableThinking, dir, known }: Options = {}) {
    const onChange = vi.fn();
    const onAllowMax = vi.fn();
    const onAgain = vi.fn();
    let setOutside: (level: EffortLevel) => void = () => {};
    let learn: (next: Partial<EffortControlProps>) => void = () => {};
    function Host() {
        const [level, setLevel] = useState(value);
        const [facts, setFacts] = useState(known);
        [setOutside, learn] = [setLevel, setFacts];
        return (
            <form dir={dir} style={dir && { direction: dir }}>
                <EffortPixelControl
                    value={level}
                    sent={sent ?? level}
                    mode={mode}
                    allowMaxInChat={allowMaxInChat}
                    unavailable={unavailable}
                    onEnableThinking={onEnableThinking}
                    onChange={(next) => { onChange(next); setLevel(next); }}
                    onAllowMax={onAllowMax}
                    onAgain={onAgain}
                    tight={false}
                    t={t}
                    {...facts}
                />
            </form>
        );
    }
    render(<Host />);
    return { onChange, onAllowMax, onAgain, setValue: (level: EffortLevel) => act(() => setOutside(level)), learn: (next: Partial<EffortControlProps>) => act(() => learn(next)) };
}

const control = () => screen.getByRole("slider", { name: "Thinking effort" });
const lineup = () => document.querySelector<HTMLElement>(".effort-lineup");
const at = (type: "pointerDown" | "pointerMove" | "pointerUp" | "pointerCancel", target: Element | Window, x: number, y = 0) =>
    fireEvent[type](target, { button: 0, pointerId: 1, clientX: x, clientY: y });
const choices = () => [...lineup()!.querySelectorAll<HTMLElement>(".effort-choice")];
/** All six stand side by side from 0 to 336 px, 70 px high, Auto first. `mirrored`: from the right. */
function measure(mirrored = false) {
    lineup()!.getBoundingClientRect = () => new DOMRect(0, -80, 336, 70);
    choices().forEach((el, i) => { el.getBoundingClientRect = () => new DOMRect((mirrored ? 5 - i : i) * 56, -74, 56, 60); });
}
const middle = (level: EffortLevel) => (placeOf(level) + 1.5) * 56;
const open = () => {
    at("pointerDown", control(), 100, 10);
    at("pointerUp", window, 100, 10);
    measure();
};

describe("the animal that shows the thinking level", () => {
    it("opens on a press and takes the level that is clicked", () => {
        const { onChange } = setup({ value: "off" });
        expect(lineup()).toBeNull();
        open();
        expect(choices().map((el) => el.textContent)).toEqual(["Auto", "Off", "Low", "Medium", "High", "Max"]);
        at("pointerDown", lineup()!, middle("high"), -50);
        at("pointerUp", window, middle("high"), -50);
        expect(onChange.mock.calls).toEqual([["high"]]);
        expect(lineup()).toBeNull();
    });

    it("shows the scene again when the level that is on is picked in the menu", () => {
        const { onChange, onAgain } = setup({ value: "max" });
        open();
        expect(onAgain).not.toHaveBeenCalled();
        at("pointerDown", lineup()!, middle("max"), -50);
        at("pointerUp", window, middle("max"), -50);
        expect(onAgain).toHaveBeenCalledTimes(1);
        expect(onChange).not.toHaveBeenCalled();
        expect(lineup()).toBeNull();
    });

    it("takes a level in one press that slides up to it", () => {
        const { onChange } = setup({ value: "low" });
        at("pointerDown", control(), 100, 10);
        measure();
        at("pointerMove", window, middle("medium"), -40);
        expect(onChange).not.toHaveBeenCalled();
        at("pointerMove", window, middle("max"), -40);
        expect(lineup()!.querySelector("[data-on]")!.textContent).toBe("Max");
        at("pointerUp", window, middle("max"), -40);
        expect(onChange.mock.calls).toEqual([["max"]]);
    });

    it("changes nothing when the slide is broken off, on Escape or on a press elsewhere", () => {
        const { onChange } = setup();
        at("pointerDown", control(), 100, 10);
        measure();
        at("pointerMove", window, middle("max"), -40);
        at("pointerCancel", window, middle("max"), -40);
        expect(lineup()).toBeNull();
        open();
        fireEvent.keyDown(control(), { key: "Escape" });
        expect(lineup()).toBeNull();
        open();
        fireEvent.pointerDown(document.body);
        expect(lineup()).toBeNull();
        expect(onChange).not.toHaveBeenCalled();
    });

    it("says when it opens and closes, also when the control goes away while it is open", () => {
        const onMenu = vi.fn();
        setup({ known: { onMenu } });
        open();
        expect(onMenu.mock.calls).toEqual([[true]]);
        fireEvent.keyDown(control(), { key: "Escape" });
        open();
        cleanup();
        expect(onMenu.mock.calls).toEqual([[true], [false], [true], [false]]);
    });

    it.each(["Enter", " ", "Tab"])("closes on %j and keeps the level the keys came to", (key) => {
        const { onChange } = setup({ value: "low" });
        open();
        fireEvent.keyDown(control(), { key: "ArrowUp" });
        // Only Tab still does what it always does: it goes on to the next button.
        expect(fireEvent.keyDown(control(), { key })).toBe(key === "Tab");
        expect(lineup()).toBeNull();
        expect(onChange.mock.calls).toEqual([["medium"]]);
    });

    it("closes on a second press", () => {
        setup();
        open();
        at("pointerDown", control(), 100, 10);
        at("pointerUp", window, 100, 10);
        expect(lineup()).toBeNull();
    });

    it.each([["ArrowUp", "high"], ["ArrowRight", "high"], ["ArrowDown", "low"], ["ArrowLeft", "low"], ["Home", "auto"], ["End", "max"]])("%s goes to %s", (key, level) => {
        const { onChange } = setup();
        fireEvent.keyDown(control(), { key });
        expect(onChange.mock.calls).toEqual([[level]]);
        expect(control().getAttribute("aria-valuetext")!.toLowerCase()).toBe(level);
    });

    it("mirrors the side keys in a right-to-left layout", () => {
        const { onChange } = setup({ dir: "rtl" });
        fireEvent.keyDown(control(), { key: "ArrowLeft" });
        expect(onChange.mock.calls).toEqual([["high"]]);
    });

    it("finds the level under the pointer in a right-to-left layout", () => {
        const { onChange } = setup({ dir: "rtl" });
        open();
        measure(true);
        at("pointerDown", lineup()!, 30, -50);
        at("pointerUp", window, 30, -50);
        expect(onChange.mock.calls).toEqual([["max"]]);
    });

    it("keeps Max locked in Chat, says so and leads to the setting", () => {
        const { onChange, onAllowMax } = setup({ value: "high", mode: "chat", allowMaxInChat: false });
        open();
        expect(lineup()!.querySelectorAll(".effort-choice svg")).toHaveLength(1);
        expect(choices()[5].querySelector("svg")).toBeTruthy();
        at("pointerDown", lineup()!, middle("max"), -50);
        at("pointerUp", window, middle("max"), -50);
        expect(onChange).not.toHaveBeenCalled();
        fireEvent.click(screen.getByRole("status").querySelector("button")!);
        expect(onAllowMax).toHaveBeenCalledOnce();
        expect(screen.queryByRole("status")).toBeNull();
    });

    it("stops the arrow key at a locked Max with the same note", () => {
        const { onChange } = setup({ value: "high", mode: "chat", allowMaxInChat: false });
        fireEvent.keyDown(control(), { key: "ArrowUp" });
        expect(onChange).not.toHaveBeenCalled();
        expect(screen.getByRole("status").textContent).toContain("Max is off in Chat.");
    });

    it("says a level that changed from elsewhere, and leaves its own changes to the slider", () => {
        const { setValue } = setup({ value: "low" });
        const news = document.querySelector("[aria-live=polite]")!;
        expect(news.textContent).toBe("");
        control().focus();
        fireEvent.keyDown(control(), { key: "ArrowUp" });
        expect(news.textContent).toBe("");
        control().blur();
        setValue("max");
        expect(news.textContent).toBe("Effort: Max");
    });

    it("shows the level that is really sent beside the chosen one", () => {
        setup({ value: "max", sent: "high" });
        expect(document.querySelector(".effort-word [data-on]")!.textContent).toBe("Max → High");
        expect(control().getAttribute("aria-valuetext")).toContain("High");
    });

    it("shows Off for a model that can't think, and asks before it turns thinking on", () => {
        const ask = vi.fn();
        const { onChange } = setup({ value: "high", unavailable: "can't think", onEnableThinking: ask });
        expect(document.querySelector(".effort-word [data-on]")!.textContent).toBe("Off");
        at("pointerDown", control(), 100, 10);
        at("pointerUp", window, 100, 10);
        fireEvent.click(control());
        fireEvent.keyDown(control(), { key: "Enter" });
        expect(lineup()).toBeNull();
        expect(ask.mock.calls).toEqual([["high"], ["high"]]);
        expect(onChange).not.toHaveBeenCalled();
    });

    it("can't be reached by key when there is nothing to ask", () => {
        setup({ unavailable: "can't think" });
        expect(control().tabIndex).toBe(-1);
        expect(control().getAttribute("aria-disabled")).toBe("true");
    });
});

describe("Auto, where the model decides", () => {
    const on = () => document.querySelector(".effort-word [data-on]")!.textContent;
    const words = t("effortAutoStopsWithTools");

    it("says what it does, lights no level, comes first in the menu and is one step below Off", () => {
        const { onChange } = setup({ value: "high" });
        open();
        at("pointerDown", lineup()!, middle("auto"), -50);
        at("pointerUp", window, middle("auto"), -50);
        expect(onChange.mock.calls).toEqual([["auto"]]);
        expect(on()).toBe("Auto");
        expect(document.querySelectorAll(".effort-pips [data-on]")).toHaveLength(0);
        open();
        expect(choices().map((el) => el.hasAttribute("data-on"))).toEqual([true, false, false, false, false, false]);
        expect(choices()[0].title).toBe("the model decides");
        fireEvent.keyDown(control(), { key: "ArrowDown" });
        fireEvent.keyDown(control(), { key: "ArrowUp" });
        expect(onChange.mock.calls).toEqual([["auto"], ["off"]]);
    });

    it("knows the level the endpoint names, Off where tools stop thinking, and else none", () => {
        expect(autoLevel({})).toBeNull();
        expect(autoLevel({ endpointDefault: "medium" })).toBe(2);
        expect(autoLevel({ endpointDefault: "none" })).toBe(0);
        expect(autoLevel({ endpointDefault: "high", toolsStopAuto: true })).toBe(0);
        expect(autoLevel({ toolsStopThinking: true })).toBe(0);
    });

    it("marks the level it is known to come to, without calling it chosen", () => {
        const { setValue, learn } = setup({ value: "auto", known: { endpointDefault: "high" } });
        const marked = () => [...document.querySelectorAll(".effort-pips > i")].map((pip) => pip.hasAttribute("data-known"));
        const open = () => document.querySelector(".effort-pips")!.hasAttribute("data-open");
        expect(marked()).toEqual([false, false, false, true, false]);
        expect(open()).toBe(false);
        learn({});
        expect(marked()).not.toContain(true);
        expect(open()).toBe(true);
        setValue("low");
        expect(open()).toBe(false);
    });

    it("asks for no level when thinking is turned on for a model on Auto", () => {
        const ask = vi.fn();
        setup({ value: "auto", unavailable: "can't think", onEnableThinking: ask });
        fireEvent.keyDown(control(), { key: "Enter" });
        expect(ask.mock.calls).toEqual([["auto"]]);
    });

    it("says which level Auto is, where the endpoint names one", () => {
        setup({ value: "auto", known: { endpointDefault: "high" } });
        expect(control().getAttribute("aria-valuetext")).toBe("Auto (high)");
        expect(control().getAttribute("aria-valuenow")).toBe("-1");
    });

    it("says once by itself, and on a press later, that Auto does not think with tools", () => {
        const { learn, setValue } = setup({ value: "auto", known: { toolsStopAuto: false } });
        expect(screen.queryByRole("button", { name: words })).toBeNull();
        learn({ toolsStopAuto: true });
        expect(screen.getByRole("status").textContent).toBe(words);
        fireEvent.click(screen.getByRole("button", { name: words }));
        expect(screen.queryByRole("status")).toBeNull();
        setValue("high");
        expect(screen.queryByRole("button", { name: words })).toBeNull();
    });

    it("keeps that note closed for a model already known for it", () => {
        const { learn } = setup({ value: "auto" });
        learn({ toolsStopAuto: true });
        expect(screen.getByRole("button", { name: words })).toBeTruthy();
        expect(screen.queryByRole("status")).toBeNull();
    });

    it("says at every level but Off that a documented model does not think with tools", () => {
        const documented = t("effortStopsWithTools");
        const { setValue } = setup({ value: "medium", sent: "off", known: { toolsStopThinking: true } });
        expect(control().getAttribute("aria-valuetext")).toContain(documented);
        expect(screen.queryByRole("status")).toBeNull();
        fireEvent.keyDown(control(), { key: "ArrowUp" });
        expect(screen.getByRole("status").textContent).toBe(documented);
        setValue("off");
        expect(screen.queryByRole("button", { name: documented })).toBeNull();
    });
});

describe("the figure in the control", () => {
    afterEach(() => {
        vi.useRealTimers();
        vi.restoreAllMocks();
        vi.unstubAllGlobals();
    });

    const frames = new Map<number, FrameRequestCallback>();
    const drawn = new WeakMap<HTMLCanvasElement, string>();
    const figures = () => [...document.querySelectorAll<HTMLImageElement>(".effort-figure > img")];
    const head = (at = 0) => figures()[at].src;
    /** A clock that stands still. The function it gives lets time pass until nothing moves.
     * It counts the pictures of every figure: the control first, then the open selector. */
    function film() {
        watchDrawing();
        frames.clear();
        let [now, id] = [performance.now(), 0];
        vi.spyOn(performance, "now").mockImplementation(() => now);
        vi.spyOn(window, "requestAnimationFrame").mockImplementation((frame) => (frames.set(++id, frame), id));
        vi.spyOn(window, "cancelAnimationFrame").mockImplementation((id) => { frames.delete(id); });
        return (most = 60) => {
            const all = figures().map(({ src }) => new Set([src]));
            for (let i = 0; frames.size && i < most; i++) {
                now += 84;
                const due = [...frames.values()];
                frames.clear();
                for (const frame of due) frame(now);
                all.forEach((seen, at) => seen.add(head(at)));
            }
            if (most === 60) expect(frames.size).toBe(0);
            return all.map((seen) => seen.size);
        };
    }
    const hover = (level: EffortLevel) => at("pointerMove", lineup()!, middle(level), -50);

    it("hops to a new level and then shows what that age can do", () => {
        const roll = film();
        const { setValue, learn } = setup({ value: "low" });
        setValue("max");
        expect(roll()[0]).toBeGreaterThan(10);
        setValue("low");
        learn({ calm: true });
        const hop = roll()[0];
        expect(hop).toBeGreaterThan(2);
        expect(hop).toBeLessThan(8);
        // The animal of the scene is home again.
        learn({ calm: false });
        expect(roll()[0]).toBeGreaterThan(5);
        learn({ calm: true });
        learn({ calm: false });
        expect(roll()[0]).toBe(1);
    });

    it("plays it from the start when a scene comes in between, and once more when the level is picked again", () => {
        const roll = film();
        const { learn } = setup({ value: "high" });
        const pickAgain = () => {
            open();
            at("pointerDown", lineup()!, middle("high"), -50);
            at("pointerUp", window, middle("high"), -50);
        };
        pickAgain();
        roll(4);
        const rest = (learn({ calm: true }), head());
        expect(roll()[0]).toBe(1);
        learn({ calm: false });
        expect(roll()[0]).toBeGreaterThan(5);
        expect(head()).toBe(rest);
    });

    it("moves one figure in the open selector, the one the pointer or a key comes to", () => {
        const roll = film();
        const { onChange } = setup({ value: "low" });
        open();
        const calm = [1, 1, 1, 1, 1, 1, 1];
        const moved = () => roll().map((count, i) => (count > 2 ? i : 0)).filter(Boolean);
        expect(roll()).toEqual(calm);
        hover("max");
        expect(choices()[5].hasAttribute("data-on")).toBe(true);
        expect(moved()).toEqual([6]);
        hover("max");
        expect(roll()).toEqual(calm);
        // Half way through, the pointer goes on to the next.
        hover("medium");
        roll(5);
        hover("auto");
        expect(moved()).toEqual([1]);
        fireEvent.pointerLeave(lineup()!);
        expect(choices()[2].hasAttribute("data-on")).toBe(true);
        expect(roll()).toEqual(calm);
        fireEvent.keyDown(control(), { key: "ArrowUp" });
        expect(onChange.mock.calls).toEqual([["medium"]]);
        expect(moved()).toEqual([4]);
        // The control shows the same once the selector is closed.
        fireEvent.keyDown(control(), { key: "Escape" });
        expect(roll()[0]).toBeGreaterThan(5);
    });

    it("keeps still during a reply and with less movement", () => {
        const roll = film();
        const { setValue, learn } = setup({ value: "low", known: { busy: true } });
        setValue("max");
        expect(roll()).toEqual([1]);
        open();
        hover("high");
        expect(roll()).toEqual([1, 1, 1, 1, 1, 1, 1]);
        fireEvent.keyDown(control(), { key: "Escape" });
        learn({ busy: false });
        expect(roll()).toEqual([1]);
        vi.stubGlobal("matchMedia", (query: string) => ({ matches: query.includes("reduce"), addEventListener() {}, removeEventListener() {} }));
        setValue("medium");
        open();
        hover("high");
        expect(roll()).toEqual([1, 1, 1, 1, 1, 1, 1]);
    });
    function watchDrawing() {
        vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (this: HTMLCanvasElement) {
            return {
                createImageData: (w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }),
                putImageData: (image: ImageData) => drawn.set(this, image.data.join()),
            } as unknown as never;
        });
        vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockImplementation(function (this: HTMLCanvasElement) {
            return `data:image/png,${drawn.get(this)}`;
        });
    }

    // The browser keeps a canvas on the page in a layer of its own, which slows typing down.
    it("moves as a plain picture and never puts a canvas on the page", () => {
        const roll = film();
        const { setValue } = setup({ value: "low" });
        open();
        expect(figures()).toHaveLength(7);
        expect(document.querySelector("canvas")).toBeNull();
        fireEvent.keyDown(control(), { key: "Escape" });
        setValue("max");
        expect(roll(3)[0]).toBeGreaterThan(1);
        expect(document.querySelector("canvas")).toBeNull();
    });

    it("looks round on Auto now and then during a reply, and is still in between and afterwards", () => {
        vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
        const roll = film();
        const { learn } = setup({ value: "auto", known: { busy: true } });
        const calm = head();
        expect(roll()[0]).toBeGreaterThan(2);
        expect(head()).toBe(calm);
        act(() => void vi.advanceTimersByTime(10_000));
        expect(roll()[0]).toBeGreaterThan(2);
        learn({ busy: false });
        expect(vi.getTimerCount()).toBe(0);
        expect(roll()).toEqual([1]);
    });

    it("looks round for no age, and not with less movement", () => {
        const roll = film();
        render(<ComposerPreview effort="auto" generating />);
        expect(roll()[0]).toBeGreaterThan(2);
        cleanup();
        render(<ComposerPreview effort="high" generating />);
        expect(roll()).toEqual([1]);
        cleanup();
        vi.stubGlobal("matchMedia", (query: string) => ({ matches: query.includes("reduce"), addEventListener() {}, removeEventListener() {} }));
        render(<ComposerPreview effort="auto" generating />);
        expect(roll()).toEqual([1]);
    });

    it("leaves nothing running when it goes away in the middle of a move", () => {
        vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
        const roll = film();
        setup({ value: "auto", known: { busy: true } });
        roll(3);
        expect(frames.size).toBe(1);
        cleanup();
        expect(frames.size).toBe(0);
        expect(vi.getTimerCount()).toBe(0);
    });

    it("changes with the name at once and doesn't wait for the film", async () => {
        watchDrawing();
        const load = vi.fn(() => new Promise<void>(() => {}));
        vi.stubGlobal("Image", class { src = ""; decode = load; });
        const name = () => document.querySelector(".effort-word [data-on]")!.textContent;

        const saved = render(<ComposerPreview effort="high" />);
        const high = head();
        saved.unmount();
        render(<ComposerPreview effort="medium" />);
        const medium = head();
        expect(high).toBeTruthy();
        expect(medium).not.toBe(high);

        fireEvent.keyDown(control(), { key: "ArrowUp" });
        expect(load).toHaveBeenCalled();
        expect(name()).toBe("High");
        expect(control().getAttribute("aria-valuetext")).toBe("High");
        await vi.waitFor(() => expect(head()).not.toBe(medium), { timeout: 150, interval: 5 });
        await vi.waitFor(() => expect(head()).toBe(high), { timeout: 1000 });
    });
});

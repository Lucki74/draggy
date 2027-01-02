// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { EffortPixelControl } from "../chat/EffortPixelControl";
import { effortAge, placeOf, type EffortControlProps } from "../chat/useEffortLevel";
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
/** The five stand side by side from 0 to 330 px, 64 px high, with the line for Auto below them. */
function measure() {
    lineup()!.getBoundingClientRect = () => new DOMRect(0, -80, 330, 64);
    lineup()!.querySelector(".effort-auto")!.getBoundingClientRect = () => new DOMRect(0, -36, 330, 20);
}
const middle = (level: EffortLevel) => (placeOf(level) + 0.5) * 66;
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
        expect([...lineup()!.querySelectorAll(".effort-names > span")].map((el) => el.textContent)).toEqual(["Off", "Low", "Medium", "High", "Max"]);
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

    it("keeps Max locked in Chat, says so and leads to the setting", () => {
        const { onChange, onAllowMax } = setup({ value: "high", mode: "chat", allowMaxInChat: false });
        open();
        expect(lineup()!.querySelectorAll(".effort-names svg")).toHaveLength(1);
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

    it("lights no level, has a line of its own in the menu and is one step below Off", () => {
        const { onChange } = setup({ value: "high" });
        open();
        at("pointerDown", lineup()!, middle("high"), -26);
        at("pointerUp", window, middle("high"), -26);
        expect(onChange.mock.calls).toEqual([["auto"]]);
        expect(on()).toBe("Auto");
        expect(document.querySelectorAll(".effort-pips [data-on]")).toHaveLength(0);
        open();
        expect(lineup()!.querySelectorAll(".effort-names [data-on]")).toHaveLength(0);
        expect(lineup()!.querySelector(".effort-auto")!.hasAttribute("data-on")).toBe(true);
        fireEvent.keyDown(control(), { key: "ArrowDown" });
        fireEvent.keyDown(control(), { key: "ArrowUp" });
        expect(onChange.mock.calls).toEqual([["auto"], ["off"]]);
    });

    it("shows the age of the level the endpoint names, a hatchling for a model seen thinking, else the egg", () => {
        const age = (known: Partial<EffortControlProps>) => effortAge({ value: "auto", ...known });
        expect(age({})).toBe(0);
        expect(age({ thinksUnasked: true })).toBe(1);
        expect(age({ thinksUnasked: true, endpointDefault: "medium" })).toBe(2);
        expect(age({ thinksUnasked: true, endpointDefault: "none" })).toBe(0);
        expect(age({ endpointDefault: "high", toolsStopAuto: true })).toBe(0);
        expect(effortAge({ value: "max", toolsStopThinking: true })).toBe(4);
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

// The browser keeps every canvas in a layer of its own, which slows typing down.
describe("the figure at rest", () => {
    afterEach(() => vi.restoreAllMocks());

    it("is a plain picture, and a canvas only while the level changes", async () => {
        vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
        vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:image/png;base64,AA==");
        const { setValue } = setup({ value: "low" });
        const [canvas, picture] = [document.querySelector<HTMLCanvasElement>(".effort-figure canvas")!, document.querySelector<HTMLImageElement>(".effort-figure img")!];
        const shown = () => [canvas, picture].filter((one) => !one.hidden);
        expect(shown()).toEqual([canvas]);
        fireEvent.load(picture);
        expect(shown()).toEqual([picture]);
        setValue("high");
        await vi.waitFor(() => expect(shown()).toEqual([canvas]), { timeout: 500, interval: 5 });
        await vi.waitFor(() => { fireEvent.load(picture); expect(shown()).toEqual([picture]); }, { timeout: 2000 });
    });
});

describe("the first change of level, while its film is still loading", () => {
    afterEach(() => {
        vi.restoreAllMocks();
        vi.unstubAllGlobals();
    });

    it("changes the head and the name at once and doesn't wait for the film", async () => {
        const drawn = new WeakMap<HTMLCanvasElement, string>();
        vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (this: HTMLCanvasElement) {
            return {
                createImageData: (w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }),
                putImageData: (image: ImageData) => drawn.set(this, image.data.join()),
            } as unknown as never;
        });
        const load = vi.fn(() => new Promise<void>(() => {}));
        vi.stubGlobal("Image", class { src = ""; decode = load; });
        const head = () => drawn.get(document.querySelector<HTMLCanvasElement>(".effort-figure canvas")!);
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

// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { BURST_MS, LABEL_MS, EffortGauge, IGNITION_MS, type EffortGaugeProps } from "../chat/EffortGauge";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";
import { effortName } from "../settings/pages";
import { translations } from "../translations";
import type { EffortLevel } from "../types";

const t = (key: string) => translations.en[key] || key;

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

interface Options {
  value?: EffortLevel;
  mode?: "chat" | "code";
  allowMaxInChat?: boolean;
  unavailable?: string;
}

function renderGauge({ value = "medium", mode = "code", allowMaxInChat = true, unavailable }: Options = {}) {
  const onChange = vi.fn();
  const onAllowMax = vi.fn();
  let setOutside: (level: EffortLevel) => void = () => {};
  function Host() {
    const [level, setLevel] = useState<EffortLevel>(value);
    setOutside = setLevel;
    return (
      <EffortGauge
        value={level}
        sent={level}
        mode={mode}
        allowMaxInChat={allowMaxInChat}
        unavailable={unavailable}
        onChange={(next) => {
          onChange(next);
          setLevel(next);
        }}
        onAllowMax={onAllowMax}
        t={t}
      />
    );
  }
  render(<Host />);
  return { onChange, onAllowMax, setValue: (level: EffortLevel) => act(() => setOutside(level)) };
}

const gauge = () => screen.getByRole("slider", { name: "Thinking effort" });
const cell = (level: EffortLevel) => gauge().querySelector<HTMLElement>(`span[data-level="${level}"]:not(.effort-cell)`)!;
const lit = () => [...gauge().querySelectorAll<HTMLElement>(".effort-cell[data-lit]")].map((el) => el.dataset.level);
const igniting = () => gauge().classList.contains("is-igniting");

function click(level: EffortLevel) {
  fireEvent.pointerDown(cell(level), { button: 0, pointerId: 1 });
  fireEvent.pointerUp(window, { pointerId: 1 });
}

describe("the effort gauge", () => {
  it("lights the cells up to the level, first to last, and names it", () => {
    renderGauge({ value: "medium" });
    expect(lit()).toEqual(["low", "medium"]);
    expect(gauge().getAttribute("aria-valuetext")).toBe("Medium");
    expect(gauge().getAttribute("aria-orientation")).toBe("horizontal");
  });

  it("gives Max a tone no other level has", () => {
    renderGauge({ value: "max" });
    const tones = [...gauge().querySelectorAll<HTMLElement>(".effort-cell")].map((el) => el.dataset.tone);
    expect(tones).toEqual(["1", "1", "2", "3"]);
  });

  it("shows Auto with no cell lit, one step under Off, and goes back to it on a click", () => {
    const { onChange } = renderGauge({ value: "auto" });
    const auto = screen.getByRole("button", { name: "Auto" });
    expect(lit()).toEqual([]);
    expect(auto.getAttribute("aria-pressed")).toBe("true");
    expect(gauge().getAttribute("aria-valuenow")).toBe("-1");

    fireEvent.keyDown(gauge(), { key: "ArrowUp" });
    expect(onChange).toHaveBeenLastCalledWith("off");
    fireEvent.keyDown(gauge(), { key: "ArrowDown" });
    expect(onChange).toHaveBeenLastCalledWith("auto");
    click("high");
    fireEvent.click(auto);
    expect(onChange).toHaveBeenLastCalledWith("auto");
  });

  it("says that Auto does not think with tools, by itself once that is found out", () => {
    const show = (value: EffortLevel, toolsStopAuto: boolean) => (
      <EffortGauge value={value} sent={value} mode="code" allowMaxInChat toolsStopAuto={toolsStopAuto} onChange={vi.fn()} onAllowMax={vi.fn()} t={t} />
    );
    const words = t("effortAutoStopsWithTools");
    const { rerender } = render(show("auto", false));
    expect(screen.queryByRole("button", { name: words })).toBeNull();

    rerender(show("auto", true));
    expect(screen.getByRole("status").textContent).toBe(words);
    act(() => void vi.advanceTimersByTime(10_000));
    expect(screen.queryByRole("status")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: words }));
    expect(screen.getByRole("status").textContent).toBe(words);

    rerender(show("high", true));
    expect(screen.queryByText(words)).toBeNull();
    expect(screen.queryByRole("button", { name: words })).toBeNull();
  });

  it("keeps the note closed when the model was already known not to think with tools", () => {
    const show = (toolsStopAuto?: boolean) => (
      <EffortGauge value="auto" sent="auto" mode="code" allowMaxInChat toolsStopAuto={toolsStopAuto} onChange={vi.fn()} onAllowMax={vi.fn()} t={t} />
    );
    const { rerender } = render(show(undefined));
    rerender(show(true));
    expect(screen.getByRole("button", { name: t("effortAutoStopsWithTools") })).toBeTruthy();
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("glows faintly on Auto when the model is known to think by itself, and lights no level", () => {
    const glowing = (props: Partial<EffortGaugeProps>) => {
      cleanup();
      render(<EffortGauge value="auto" sent="auto" mode="code" allowMaxInChat onChange={vi.fn()} onAllowMax={vi.fn()} t={t} {...props} />);
      expect(document.querySelectorAll("[data-lit]")).toHaveLength(0);
      return [...document.querySelectorAll<HTMLElement>("[data-auto]")].map((cell) => cell.dataset.level);
    };
    expect(glowing({})).toEqual([]);
    expect(glowing({ thinksUnasked: true })).toEqual(["low", "medium", "high", "max"]);
    expect(glowing({ thinksUnasked: true, endpointDefault: "medium" })).toEqual(["low", "medium"]);
    expect(glowing({ thinksUnasked: true, endpointDefault: "none" })).toEqual([]);
    expect(glowing({ thinksUnasked: true, toolsStopAuto: true })).toEqual([]);
    expect(glowing({ thinksUnasked: true, unavailable: "No thinking" })).toEqual([]);
  });

  it("says at every level but Off that a documented model does not think with tools", () => {
    const show = (value: EffortLevel) => (
      <EffortGauge value={value} sent="off" mode="code" allowMaxInChat toolsStopThinking onChange={vi.fn()} onAllowMax={vi.fn()} t={t} />
    );
    const words = t("effortStopsWithTools");
    const { rerender } = render(show("auto"));
    expect(screen.getByRole("button", { name: words })).toBeTruthy();
    expect(screen.queryByRole("status")).toBeNull();

    click("high");
    expect(screen.getByRole("status").textContent).toBe(words);
    rerender(show("high"));
    expect(screen.getByRole("button", { name: words })).toBeTruthy();
    rerender(show("off"));
    expect(screen.queryByRole("button", { name: words })).toBeNull();
  });

  it("says which level Auto is, where the endpoint names one", () => {
    expect(effortName(t, "auto", "high")).toBe("Auto (high)");
    expect(effortName(t, "auto", "adaptive")).toBe("Auto (adaptive)");
    expect(effortName(t, "auto", null)).toBe("Auto");
    expect(effortName(t, "low", "high")).toBe("Low");
  });

  it("names the level and its shortcut in the tooltip, with no flyout", () => {
    renderGauge({ value: "medium" });
    fireEvent.pointerEnter(gauge().parentElement!);
    expect(screen.queryByTestId("effort-flyout")).toBeNull();
    expect(gauge().getAttribute("title")).toMatch(/Medium/);
  });

  it("names a new level in a chip beside the gauge, then takes it away", () => {
    renderGauge({ value: "off" });
    expect(screen.queryByTestId("effort-label")).toBeNull();
    click("low");
    const label = screen.getByTestId("effort-label");
    expect(label.textContent).toBe("Low");
    act(() => vi.advanceTimersByTime(LABEL_MS - 1));
    click("high");
    expect(label.textContent).toBe("High");
    expect(label.dataset.level).toBe("high");
    act(() => vi.advanceTimersByTime(LABEL_MS - 1));
    expect(screen.getByTestId("effort-label")).toBeTruthy();
    act(() => vi.advanceTimersByTime(1));
    expect(screen.queryByTestId("effort-label")).toBeNull();
  });

  it("shows no chip for a saved level on first render", () => {
    renderGauge({ value: "max" });
    expect(screen.queryByTestId("effort-label")).toBeNull();
  });

  it("dithers in the new cells and sheds two embers per level on a rise, then clears", () => {
    renderGauge({ value: "low" });
    click("high");
    const fresh = [...gauge().querySelectorAll<HTMLElement>(".effort-cell[data-fresh]")].map((el) => el.dataset.level);
    expect(fresh).toEqual(["medium", "high"]);
    expect(screen.getByTestId("effort-embers").children).toHaveLength(6);
    act(() => vi.advanceTimersByTime(BURST_MS));
    expect(screen.queryByTestId("effort-embers")).toBeNull();
    expect(gauge().querySelector(".effort-cell[data-fresh]")).toBeNull();
  });

  it("plays nothing on a drop", () => {
    renderGauge({ value: "high" });
    click("low");
    expect(screen.queryByTestId("effort-embers")).toBeNull();
    expect(gauge().querySelector(".effort-cell[data-fresh]")).toBeNull();
  });

  it("names why in the tooltip when the model cannot think", () => {
    renderGauge({ unavailable: "qwen cannot think" });
    expect(gauge().getAttribute("title")).toBe("qwen cannot think");
  });

  it("sets the level a cell is clicked at", () => {
    const { onChange } = renderGauge({ value: "low" });
    click("high");
    expect(onChange).toHaveBeenLastCalledWith("high");
    expect(lit()).toEqual(["low", "medium", "high"]);
  });

  it("steps down one when the lit top cell is clicked again", () => {
    const { onChange } = renderGauge({ value: "high" });
    click("high");
    expect(onChange).toHaveBeenLastCalledWith("medium");
  });

  it("scrubs on a drag and commits only on release", () => {
    const { onChange } = renderGauge({ value: "low" });
    fireEvent.pointerDown(cell("low"), { button: 0, pointerId: 1 });
    fireEvent.pointerOver(cell("medium"), { pointerId: 1 });
    fireEvent.pointerOver(cell("high"), { pointerId: 1 });
    expect(onChange).not.toHaveBeenCalled();
    expect(lit()).toEqual(["low", "medium", "high"]);
    fireEvent.pointerUp(window, { pointerId: 1 });
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenLastCalledWith("high");
  });

  it("moves with the arrow keys and jumps with Home and End", () => {
    const { onChange } = renderGauge({ value: "medium" });
    fireEvent.keyDown(gauge(), { key: "ArrowUp" });
    expect(onChange).toHaveBeenLastCalledWith("high");
    fireEvent.keyDown(gauge(), { key: "ArrowDown" });
    expect(onChange).toHaveBeenLastCalledWith("medium");
    fireEvent.keyDown(gauge(), { key: "ArrowRight" });
    expect(onChange).toHaveBeenLastCalledWith("high");
    fireEvent.keyDown(gauge(), { key: "ArrowLeft" });
    expect(onChange).toHaveBeenLastCalledWith("medium");
    fireEvent.keyDown(gauge(), { key: "Home" });
    expect(onChange).toHaveBeenLastCalledWith("auto");
    fireEvent.keyDown(gauge(), { key: "End" });
    expect(onChange).toHaveBeenLastCalledWith("max");
  });

  it("raises the level with the arrow that points the way the cells fill in a right-to-left layout", () => {
    const { onChange } = renderGauge({ value: "medium" });
    gauge().style.direction = "rtl";
    fireEvent.keyDown(gauge(), { key: "ArrowLeft" });
    expect(onChange).toHaveBeenLastCalledWith("high");
    fireEvent.keyDown(gauge(), { key: "ArrowRight" });
    expect(onChange).toHaveBeenLastCalledWith("medium");
  });

  it("starts the embers at the last lit cell, from the start of the row", () => {
    renderGauge({ value: "low" });
    click("high");
    expect(screen.getByTestId("effort-embers").style.insetInlineStart).toBe("28.5px");
  });

  it("takes no input and lights nothing when the model cannot think", () => {
    const { onChange } = renderGauge({ value: "high", unavailable: "qwen cannot think" });
    expect(lit()).toEqual([]);
    expect(gauge().getAttribute("aria-disabled")).toBe("true");
    expect(gauge().title).toBe("qwen cannot think");
    fireEvent.keyDown(gauge(), { key: "ArrowUp" });
    expect(onChange).not.toHaveBeenCalled();
  });
});

describe("Max in Chat when the setting caps it", () => {
  it("shows Max unlit, says why, and links to the setting", () => {
    const { onChange, onAllowMax } = renderGauge({ value: "high", mode: "chat", allowMaxInChat: false });
    expect(cell("max").title).toBe("Max: Max is off in Chat.");
    click("max");
    expect(onChange).not.toHaveBeenCalled();
    expect(lit()).toEqual(["low", "medium", "high"]);
    expect(igniting()).toBe(false);
    expect(screen.getByRole("status").textContent).toContain("Max is off in Chat.");
    fireEvent.click(screen.getByRole("button", { name: "Allow it in Settings." }));
    expect(onAllowMax).toHaveBeenCalled();
  });

  it("stops the arrow key at the cap with the same note", () => {
    const { onChange } = renderGauge({ value: "high", mode: "chat", allowMaxInChat: false });
    fireEvent.keyDown(gauge(), { key: "ArrowUp" });
    expect(onChange).not.toHaveBeenCalled();
    expect(screen.getByRole("status").textContent).toContain("Max is off in Chat.");
  });
});

describe("Ignition", () => {
  it("plays on a click into Max, then announces it once", () => {
    renderGauge({ value: "high" });
    click("max");
    expect(igniting()).toBe(true);
    expect(document.querySelector("[aria-live=polite]")!.textContent).toBe("");
    act(() => vi.advanceTimersByTime(IGNITION_MS));
    expect(igniting()).toBe(false);
    expect(document.querySelector("[aria-live=polite]")!.textContent).toBe("Effort: Max");
  });

  it("plays on a drag released at Max", () => {
    renderGauge({ value: "low" });
    fireEvent.pointerDown(cell("low"), { button: 0, pointerId: 1 });
    fireEvent.pointerOver(cell("max"), { pointerId: 1 });
    expect(igniting()).toBe(false);
    fireEvent.pointerUp(window, { pointerId: 1 });
    expect(igniting()).toBe(true);
  });

  it("plays when a model switch restores Max", () => {
    const { setValue } = renderGauge({ value: "medium" });
    setValue("max");
    expect(igniting()).toBe(true);
  });

  it("does not play on launch with a saved Max", () => {
    renderGauge({ value: "max" });
    expect(igniting()).toBe(false);
    expect(lit()).toEqual(["low", "medium", "high", "max"]);
  });

  it("does not play on a second click, which steps down instead", () => {
    const { onChange } = renderGauge({ value: "max" });
    click("max");
    expect(onChange).toHaveBeenLastCalledWith("high");
    expect(igniting()).toBe(false);
  });

  it("plays when Ctrl+Shift+E cycles into Max", () => {
    render(<ComposerPreview effort="high" />);
    fireEvent.keyDown(window, { key: "E", ctrlKey: true, shiftKey: true });
    expect(screen.getByRole("slider", { name: "Thinking effort" }).classList.contains("is-igniting")).toBe(true);
  });
});

describe("a model whose provider takes tools only without thinking", () => {
  it("shows no level as sent and says why when one is picked", () => {
    const words = t("effortStopsWithTools");
    render(<EffortGauge value="medium" sent="off" mode="code" allowMaxInChat toolsStopThinking onChange={vi.fn()} onAllowMax={vi.fn()} t={t} />);
    expect(gauge().getAttribute("aria-valuetext")).toContain(words);
    expect(screen.queryByRole("status")).toBeNull();
    click("high");
    expect(screen.getByRole("status").textContent).toBe(words);
  });
});

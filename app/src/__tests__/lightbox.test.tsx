// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { setUiLanguage } from "../i18n";
import { Lightbox } from "../ui/Lightbox";
import { escapeIsFree, registerOverlay, wholeWindow } from "../ui/overlays";

// The viewer opens fitted, zooms from the keyboard and the wheel, and toggles between fit and 100%.

const rect = { width: 800, height: 600, left: 0, top: 0, right: 800, bottom: 600, x: 0, y: 0, toJSON: () => ({}) };

function open(onClose = vi.fn()) {
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(rect as DOMRect);
  const view = render(<Lightbox open src="x.png" alt="a picture" onClose={onClose} />);
  const img = document.body.querySelector("img") as HTMLImageElement;
  Object.defineProperty(img, "naturalWidth", { value: 2000 });
  Object.defineProperty(img, "naturalHeight", { value: 1000 });
  fireEvent.load(img);
  return { onClose, img, view };
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("the image viewer", () => {
  it("names a picture without a description in the language of the interface", () => {
    setUiLanguage("es");
    render(<Lightbox open src="x.png" onClose={vi.fn()} />);
    setUiLanguage("en");
    expect(screen.getByRole("dialog", { name: "Vista previa de la imagen" })).toBeTruthy();
  });

  it("opens with the whole picture fitted", () => {
    open();
    expect(screen.getByLabelText("Toggle fit and actual size").textContent).toBe("40%");
  });

  it("zooms with the plus and minus keys and goes back to fit on 0", () => {
    open();
    fireEvent.keyDown(window, { key: "+" });
    expect(screen.getByLabelText("Toggle fit and actual size").textContent).toBe("50%");
    fireEvent.keyDown(window, { key: "-" });
    fireEvent.keyDown(window, { key: "-" });
    expect(screen.getByLabelText("Toggle fit and actual size").textContent).toBe("32%");
    fireEvent.keyDown(window, { key: "0" });
    expect(screen.getByLabelText("Toggle fit and actual size").textContent).toBe("40%");
  });

  it("leaves the picture alone when Ctrl or Cmd is held, which zooms the window", () => {
    open();
    fireEvent.keyDown(window, { key: "+", ctrlKey: true });
    fireEvent.keyDown(window, { key: "-", metaKey: true });
    fireEvent.keyDown(window, { key: "1", metaKey: true });
    expect(screen.getByLabelText("Toggle fit and actual size").textContent).toBe("40%");
  });

  it("shows actual size on 1 and toggles on double-click", () => {
    open();
    fireEvent.keyDown(window, { key: "1" });
    expect(screen.getByLabelText("Toggle fit and actual size").textContent).toBe("100%");

    fireEvent.doubleClick(document.body.querySelector(".cursor-grab") as HTMLElement);
    expect(screen.getByLabelText("Toggle fit and actual size").textContent).toBe("40%");
  });

  it("lets go of the picture when a drag is interrupted", () => {
    const { img } = open();
    fireEvent.keyDown(window, { key: "1" });
    const stage = document.body.querySelector(".cursor-grab") as HTMLElement;
    fireEvent.pointerDown(stage, { button: 0, clientX: 100, clientY: 100 });
    fireEvent.pointerCancel(stage);
    const before = img.style.transform;
    fireEvent.pointerMove(stage, { clientX: 200, clientY: 100 });
    expect(img.style.transform).toBe(before);
    expect(stage.className).toContain("cursor-grab");
    expect(stage.className).not.toContain("cursor-grabbing");
  });

  it("zooms with the wheel and closes on Escape", () => {
    const { onClose } = open();
    fireEvent.wheel(document.body.querySelector(".cursor-grab") as HTMLElement, { deltaY: -200, clientX: 400, clientY: 300 });
    expect(Number.parseFloat(screen.getByLabelText("Toggle fit and actual size").textContent ?? "0")).toBeGreaterThan(40);

    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(onClose).toHaveBeenCalled();
  });

  it("stays open when a drag ends on the stage", () => {
    const { onClose } = open();
    const stage = document.body.querySelector(".cursor-grab") as HTMLElement;
    fireEvent.pointerDown(stage, { button: 0, clientX: 100, clientY: 100 });
    fireEvent.pointerMove(stage, { clientX: 160, clientY: 120 });
    fireEvent.pointerUp(stage);
    fireEvent.click(stage);
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.pointerDown(stage, { button: 0, clientX: 100, clientY: 100 });
    fireEvent.pointerUp(stage);
    fireEvent.click(stage);
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

describe("Lightbox and the focus", () => {
  it("takes the focus and gives it back", () => {
    const page = (open: boolean) => (
      <>
        <button>Behind</button>
        <Lightbox open={open} src="data:image/png;base64,AA" onClose={() => {}} />
      </>
    );
    const { rerender } = render(page(false));
    const behind = screen.getByRole("button", { name: "Behind" });
    behind.focus();
    rerender(page(true));
    expect(screen.getByRole("dialog").contains(document.activeElement)).toBe(true);
    rerender(page(false));
    expect(document.activeElement).toBe(behind);
  });
});

describe("Lightbox and the agent's Escape", () => {
  it("keeps Escape taken while one of two whole-window layers is still open", () => {
    const closeSettings = registerOverlay(wholeWindow);
    const closeDialog = registerOverlay(wholeWindow);
    closeDialog();
    const stillTaken = !escapeIsFree(new KeyboardEvent("keydown", { key: "Escape" }));
    closeSettings();
    expect(stillTaken).toBe(true);
    expect(escapeIsFree(new KeyboardEvent("keydown", { key: "Escape" }))).toBe(true);
  });

  it("keeps Escape from stopping the agent while the image is open", () => {
    const seen: boolean[] = [];
    const listen = (event: KeyboardEvent) => seen.push(escapeIsFree(event));
    document.addEventListener("keydown", listen);
    const { onClose, view } = open();
    fireEvent.keyDown(document, { key: "Escape" });
    view.unmount();
    fireEvent.keyDown(document, { key: "Escape" });
    document.removeEventListener("keydown", listen);
    expect(onClose).toHaveBeenCalledOnce();
    // The viewer keeps the first press to itself, so only the one after it closed is heard.
    expect(seen).toEqual([true]);
  });
});

// @vitest-environment jsdom
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import PermissionPicker from "../chat/PermissionPicker";
import { permissionModes } from "../app/modes";
import { translations } from "../translations";
import type { PermissionMode } from "../types";

const t = (key: string) => translations.en[key] || key;

function Picker({ onPick, start = "ask" }: { onPick: (mode: PermissionMode) => void; start?: PermissionMode }) {
  const [open, setOpen] = useState(false);
  return <PermissionPicker mode={start} open={open} onOpenChange={setOpen} onPick={onPick} onEnableTools={vi.fn()} commandsOutside={false} t={t} />;
}

const trigger = () => screen.getByRole("button", { name: /^Permissions/ });
/** The sentence under the rows. The others lie under it unseen, to keep the height. */
const told = () => [...screen.getByRole("menu").querySelectorAll("p")].filter((line) => !line.classList.contains("invisible")).map((line) => line.textContent);

afterEach(cleanup);

describe("the permission menu", () => {
  it("opens on the mode in use and names every row with its whole sentence", () => {
    render(<Picker onPick={vi.fn()} />);
    fireEvent.click(trigger());

    const rows = screen.getAllByRole("menuitemradio");
    expect(rows.map((row) => row.getAttribute("aria-checked"))).toEqual(["false", "true", "false", "false", "false"]);
    expect(document.activeElement).toBe(rows[1]);
    for (const { label, hint } of permissionModes(false)) expect(screen.getByRole("menuitemradio", { name: `${t(label)} ${t(hint)}` })).toBeTruthy();
  });

  it("tells about the row the keys or the pointer are on", () => {
    render(<Picker onPick={vi.fn()} />);
    fireEvent.click(trigger());
    const hints = permissionModes(false).map((mode) => t(mode.hint));

    expect(told()).toEqual([hints[1]]);
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(told()).toEqual([hints[2]]);
    fireEvent.mouseEnter(screen.getByRole("menuitemradio", { name: /^YOLO/ }));
    expect(told()).toEqual([hints[4]]);
  });

  it("still asks before YOLO, by click and by digit", () => {
    const onPick = vi.fn();
    render(<Picker onPick={onPick} />);
    fireEvent.click(trigger());
    fireEvent.click(screen.getByRole("menuitemradio", { name: /^YOLO/ }));
    expect(onPick).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));

    fireEvent.click(trigger());
    fireEvent.keyDown(document.activeElement!, { key: "5" });
    expect(onPick).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "YOLO" }));
    expect(onPick).toHaveBeenCalledExactlyOnceWith("auto");
  });

  it("finds its place again when the window changes size", () => {
    render(<Picker onPick={vi.fn()} />);
    fireEvent.click(trigger());
    const height = window.innerHeight;
    const highest = screen.getByRole("menu").style.maxHeight;
    window.innerHeight = height - 200;
    fireEvent(window, new Event("resize"));
    window.innerHeight = height;
    expect(parseFloat(screen.getByRole("menu").style.maxHeight)).toBe(parseFloat(highest) - 200);
  });

  it("closes on Escape and on a press beside it, and Escape gives the shield its focus back", () => {
    render(<Picker onPick={vi.fn()} />);
    fireEvent.click(trigger());
    fireEvent.pointerDown(screen.getAllByRole("menuitemradio")[0]);
    expect(screen.getByRole("menu")).toBeTruthy();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(trigger());

    fireEvent.click(trigger());
    fireEvent.pointerDown(document.body);
    expect(screen.queryByRole("menu")).toBeNull();
  });
});

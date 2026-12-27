// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Select } from "../settings/Controls";

const options = [
  { id: "", label: "Automatic" },
  { id: "small", label: "Small", hint: "4 GB" },
  { id: "large", label: "Large", disabled: true },
];

afterEach(cleanup);

describe("a picker for assistive tools", () => {
  it("keeps its label as the name and says what is chosen as the value", () => {
    const { rerender } = render(<Select label="Model" value="small" options={options} onChange={() => {}} />);
    // Browsers read a combobox's text as its value. A plain button would have lost it to the label.
    const picker = screen.getByRole("combobox", { name: "Model" });
    expect(picker.textContent).toBe("Small");

    rerender(<Select label="Model" value="" options={options} onChange={() => {}} />);
    expect(picker.textContent).toBe("Automatic");
    // A model that was removed is still named, not swapped for another one.
    rerender(<Select label="Model" value="gone.gguf" options={options} onChange={() => {}} />);
    expect(picker.textContent).toBe("gone.gguf");
  });

  it("says whether it is open, which list is its own and which option is chosen", () => {
    const onChange = vi.fn();
    render(<Select label="Model" value="small" options={options} onChange={onChange} />);
    const picker = screen.getByRole("combobox", { name: "Model", expanded: false });
    expect(picker.getAttribute("aria-controls")).toBeNull();

    fireEvent.click(picker);
    expect(screen.getByRole("combobox", { name: "Model", expanded: true })).toBe(picker);
    expect(picker.getAttribute("aria-controls")).toBe(screen.getByRole("listbox", { name: "Model" }).id);
    expect(screen.getAllByRole("option", { selected: true }).map((option) => option.textContent)).toEqual(["Small4 GB"]);
    expect(screen.getAllByRole("option", { selected: false })).toHaveLength(2);

    fireEvent.click(screen.getByRole("option", { name: "Automatic" }));
    expect(onChange).toHaveBeenCalledWith("");
    expect(picker.getAttribute("aria-expanded")).toBe("false");
  });
});

describe("a picker with the keyboard", () => {
  function picker(value = "small") {
    const onChange = vi.fn();
    render(<Select label="Model" value={value} options={[...options, { id: "tiny", label: "Tiny" }]} onChange={onChange} />);
    const button = screen.getByRole("combobox", { name: "Model" });
    button.focus();
    /** The option a screen reader hears, which is also the marked one. */
    const active = () => {
      const id = button.getAttribute("aria-activedescendant");
      return id && document.getElementById(id)?.textContent;
    };
    return { button, onChange, active, press: (key: string, more = {}) => fireEvent.keyDown(document.activeElement!, { key, ...more }) };
  }

  it("opens on the chosen option and moves with the arrow keys, past what cannot be chosen", () => {
    const { button, active, press, onChange } = picker();
    expect(active()).toBeNull();
    press("ArrowDown");
    expect(button.getAttribute("aria-expanded")).toBe("true");
    expect(active()).toBe("Small4 GB");
    press("ArrowDown");
    expect(active()).toBe("Tiny");
    press("ArrowDown");
    expect(active()).toBe("Tiny");
    press("Home");
    expect(active()).toBe("Automatic");
    press("ArrowUp");
    expect(active()).toBe("Automatic");
    press("End");
    expect(active()).toBe("Tiny");
    expect(onChange).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(button);
  });

  it.each(["Enter", " "])("chooses with %j and stays on the button", (key) => {
    const { button, press, onChange } = picker();
    press("ArrowDown");
    press("ArrowDown");
    // Held down since it opened the list, the key chooses nothing.
    expect(press(key, { repeat: true })).toBe(false);
    expect(onChange).not.toHaveBeenCalled();
    // Not left to the browser, which would click the button and open the list again.
    expect(press(key)).toBe(false);
    expect(onChange).toHaveBeenCalledExactlyOnceWith("tiny");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(document.activeElement).toBe(button);
  });

  it("closes with Escape and with Tab without choosing", () => {
    const { button, press, onChange } = picker();
    press("ArrowUp");
    expect(screen.getByRole("listbox")).toBeTruthy();
    press("Escape");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(document.activeElement).toBe(button);
    press("ArrowDown");
    expect(screen.getByRole("listbox")).toBeTruthy();
    // Tab is left to the browser, which goes on to the next control and not into the list.
    expect(press("Tab")).toBe(true);
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(onChange).not.toHaveBeenCalled();
  });

  it("goes back to the button after a click on an option", () => {
    const { button, onChange } = picker();
    button.blur();
    fireEvent.click(button);
    expect(document.activeElement).toBe(button);
    const option = screen.getByRole("option", { name: "Tiny" });
    expect(option.tabIndex).toBe(-1);
    expect(fireEvent.mouseDown(option)).toBe(false);
    option.focus();
    fireEvent.click(option);
    expect(onChange).toHaveBeenCalledExactlyOnceWith("tiny");
    expect(document.activeElement).toBe(button);
  });
});

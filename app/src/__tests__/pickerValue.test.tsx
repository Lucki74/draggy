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

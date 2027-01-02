// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import PermissionPicker from "../chat/PermissionPicker";
import { translations } from "../translations";
import { Icon, type IconName } from "../ui";

const t = (key: string) => translations.en[key] || key;

afterEach(cleanup);

function renderPicker(toolsUnavailable: boolean) {
  const onPick = vi.fn();
  const onEnableTools = vi.fn<(carryOn: () => void) => void>();
  render(
    <PermissionPicker
      mode="plan"
      open
      onOpenChange={vi.fn()}
      onPick={onPick}
      toolsUnavailable={toolsUnavailable}
      onEnableTools={onEnableTools}
      t={t}
    />,
  );
  return { onPick, onEnableTools };
}

describe("PermissionPicker for a model that cannot use tools", () => {
  it("offers every mode when it can", () => {
    renderPicker(false);

    for (const option of screen.getAllByRole("menuitemradio")) {
      expect(option.getAttribute("aria-disabled")).toBeNull();
    }
  });

  it("keeps every mode open, and says which need tools", () => {
    renderPicker(true);

    const byName = (name: string) => screen.getByRole("menuitemradio", { name: new RegExp(name) }) as HTMLButtonElement;

    expect(byName("Plan only").title).toBe("");
    for (const name of ["Ask first", "Smart", "YOLO"]) {
      expect(byName(name).getAttribute("aria-disabled")).toBeNull();
      expect(byName(name).title).toBe("Needs a model that supports tools");
    }
  });

  it("asks for tools before picking a mode that needs them", () => {
    const { onPick, onEnableTools } = renderPicker(true);

    fireEvent.click(screen.getByRole("menuitemradio", { name: /^Smart/ }));
    expect(onPick).not.toHaveBeenCalled();
    act(() => onEnableTools.mock.calls[0][0]());
    expect(onPick).toHaveBeenCalledWith("smart");
  });

  it("still asks YOLO's own question after tools are turned on", () => {
    const { onPick, onEnableTools } = renderPicker(true);

    fireEvent.click(screen.getByRole("menuitemradio", { name: /YOLO/ }));
    act(() => onEnableTools.mock.calls[0][0]());
    expect(onPick).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "YOLO" }));
    expect(onPick).toHaveBeenCalledWith("auto");
  });

  it("picks Plan only without asking", () => {
    const { onPick, onEnableTools } = renderPicker(true);

    fireEvent.click(screen.getByRole("menuitemradio", { name: /Plan only/ }));
    expect(onPick).toHaveBeenCalledWith("plan");
    expect(onEnableTools).not.toHaveBeenCalled();
  });
});

describe("PermissionPicker warning", () => {
  const renderClosed = (toolsUnavailable: boolean) =>
    render(
      <PermissionPicker
        mode="plan"
        open={false}
        onOpenChange={vi.fn()}
        onPick={vi.fn()}
        toolsUnavailable={toolsUnavailable}
        onEnableTools={vi.fn()}
        t={t}
      />,
    );

  it("puts a warning icon in place of the shield when the model has no tools", () => {
    renderClosed(true);

    expect(screen.queryByTestId("permission-shield")).toBeNull();
    // It takes the shield's place on the button.
    const pill = screen.getByRole("button", { name: /Plan only/ });
    expect(pill.firstElementChild?.contains(screen.getByTestId("no-tools-warning"))).toBe(true);

    const warning = screen.getByTestId("no-tools-warning");
    expect(warning.getAttribute("aria-label")).toBe("Needs a model that supports tools");
    expect(warning.getAttribute("class")).toContain("text-warn");
    expect(screen.getByRole("button", { name: /Plan only/ }).title).toBe(
      "Permissions: Plan only (Ctrl+Shift+M). Needs a model that supports tools",
    );
  });

  it("shows no warning when the model can use tools", () => {
    renderClosed(false);

    expect(screen.queryByTestId("no-tools-warning")).toBeNull();
    expect(screen.getByTestId("permission-shield")).toBeTruthy();
    expect(screen.getByRole("button", { name: /Plan only/ }).title).toBe("Permissions: Plan only (Ctrl+Shift+M)");
  });

  it("follows the mode with its icon and warns in turbo", () => {
    const glyph = (name: IconName) => {
      const { container } = render(<Icon name={name} size={20} />);
      const html = container.innerHTML;
      cleanup();
      return html;
    };
    const names: IconName[] = ["shield", "shield-star", "shield-triangle", "shield-warning", "lightbulb"];
    const shield = (mode: "ask" | "smart" | "turbo" | "auto" | "plan") => {
      const drawn = names.map(glyph);
      render(<PermissionPicker mode={mode} open={false} onOpenChange={vi.fn()} onPick={vi.fn()} toolsUnavailable={false} onEnableTools={vi.fn()} t={t} />);
      const button = screen.getByRole("button", { name: /^Permissions/ });
      const name = names[drawn.indexOf(screen.getByTestId("permission-shield").innerHTML)];
      const warn = button.className.includes("!text-warn");
      cleanup();
      return { name, warn };
    };
    expect(shield("ask")).toEqual({ name: "shield", warn: false });
    expect(shield("smart")).toEqual({ name: "shield-star", warn: false });
    expect(shield("turbo")).toEqual({ name: "shield-warning", warn: true });
    expect(shield("auto")).toEqual({ name: "shield-triangle", warn: true });
    expect(shield("plan")).toEqual({ name: "lightbulb", warn: false });
  });
});

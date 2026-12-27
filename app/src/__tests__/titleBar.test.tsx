// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import TitleBar from "../app/TitleBar";
import { translations } from "../translations";

const t = (key: string) => translations.en[key] || key;

afterEach(cleanup);

describe("TitleBar", () => {
  it("is a 40px bar with a line below and no chat title where the page draws the caption buttons", () => {
    render(<TitleBar t={t} sidebarOpen={true} onToggleSidebar={() => {}} title="Harbour tides" />);
    const classes = screen.getByRole("banner").className.split(/\s+/);
    expect(classes).toEqual(expect.arrayContaining(["h-10", "border-b", "ps-3", "pe-[140px]"]));
    expect(screen.queryByText("Harbour tides")).toBeNull();
    expect(document.querySelector("[data-region=sidebar-top]")).toBeNull();
  });

  it("renders the sidebar button and no update indicator without an update", () => {
    render(<TitleBar t={t} sidebarOpen={true} onToggleSidebar={() => {}} />);

    expect(screen.getByRole("button", { name: /Hide sidebar/ })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Update to latest version" })).toBeNull();
  });

  it("shows the update indicator as a keyboard-reachable button outside the drag region", () => {
    const onOpenUpdate = vi.fn();
    render(<TitleBar t={t} onOpenUpdate={onOpenUpdate} sidebarOpen={true} onToggleSidebar={() => {}} />);

    const button = screen.getByRole("button", { name: "Update to latest version" });
    expect(button.tagName).toBe("BUTTON");
    expect(button.className).toContain("no-drag");
    fireEvent.click(button);
    expect(onOpenUpdate).toHaveBeenCalledOnce();
  });

  it("calls onToggleSidebar when sidebar toggle button is clicked", () => {
    const onToggle = vi.fn();
    render(
      <TitleBar
        t={t}
        sidebarOpen={false}
        onToggleSidebar={onToggle}
      />,
    );

    const button = screen.getByRole("button", { name: /Show sidebar/ });
    fireEvent.click(button);
    expect(onToggle).toHaveBeenCalledTimes(1);
  });

  it("renders diff stats and invokes onOpenDiff when clicked", () => {
    const onOpenDiff = vi.fn();
    render(
      <TitleBar
        t={t}
        diffStats={{ added: 12, removed: 1 }}
        onOpenDiff={onOpenDiff}
        sidebarOpen={true}
        onToggleSidebar={() => {}}
      />,
    );

    const diffBtn = screen.getByRole("button", { name: /Open changes/ });
    expect(screen.getByText("+12")).toBeTruthy();
    expect(screen.getByText("−1")).toBeTruthy();

    fireEvent.click(diffBtn);
    expect(onOpenDiff).toHaveBeenCalledTimes(1);
  });

  it("opens and closes the right sidebar with one button, and has no menu", () => {
    const onToggleDock = vi.fn();
    const bar = (dockOpen: boolean) => <TitleBar t={t} sidebarOpen onToggleSidebar={() => {}} dockOpen={dockOpen} onToggleDock={onToggleDock} />;
    const { rerender } = render(bar(false));
    fireEvent.click(screen.getByRole("button", { name: "Show right sidebar" }));
    rerender(bar(true));
    fireEvent.click(screen.getByRole("button", { name: "Hide right sidebar" }));

    expect(onToggleDock).toHaveBeenCalledTimes(2);
    expect(document.querySelector("[aria-haspopup]")).toBeNull();
  });

  it("shows plan progress during a run and opens the plan on click", () => {
    const onOpenPlan = vi.fn();
    render(
      <TitleBar t={t} sidebarOpen onToggleSidebar={() => {}} onOpenPlan={onOpenPlan} planProgress="3 of 7" />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Plan: 3 of 7" }));
    expect(onOpenPlan).toHaveBeenCalled();
  });

  it("hides plan progress when no run is going", () => {
    render(<TitleBar t={t} sidebarOpen onToggleSidebar={() => {}} onOpenPlan={() => {}} />);

    expect(screen.queryByRole("button", { name: /^Plan:/ })).toBeNull();
  });
});

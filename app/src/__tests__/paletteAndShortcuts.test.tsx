// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { ShortcutsSheet } from "../ui/ShortcutsSheet";
import { CommandPalette, type PaletteItem } from "../ui/CommandPalette";
import { translations } from "../translations";

const t = (key: string) => translations.en[key] || key;

afterEach(cleanup);

describe("ShortcutsSheet", () => {
  it("renders when open and closes on close button", () => {
    const onClose = vi.fn();
    const { rerender } = render(<ShortcutsSheet open={false} onClose={onClose} t={t} />);
    expect(screen.queryByRole("dialog")).toBeNull();

    rerender(<ShortcutsSheet open onClose={onClose} t={t} />);
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getAllByText(t("keyboardShortcuts")).length).toBeGreaterThan(0);
    expect(within(dialog).getByText(t("commandPalette"))).toBeTruthy();

    fireEvent.click(within(dialog).getByRole("button", { name: t("closeDialog") }));
    expect(onClose).toHaveBeenCalled();
  });

  it("lists the three ways to send during a reply", () => {
    render(<ShortcutsSheet open onClose={vi.fn()} t={t} />);
    const dialog = screen.getByRole("dialog");
    const keyFor = (label: string) => within(dialog).getByText(t(label)).parentElement?.querySelector("kbd")?.textContent;

    expect(keyFor("queueSendNext")).toBe("Enter");
    expect(keyFor("queueAdd")).toBe("Ctrl+Enter");
    expect(keyFor("queueSendNow")).toBe("Ctrl+Shift+Enter");
  });
});

describe("CommandPalette", () => {
  const items: PaletteItem[] = [
    { id: "new-chat", label: "New discussion", category: "Actions", shortcut: "Ctrl+N", onSelect: vi.fn() },
    { id: "files", label: "Files", category: "Panes", shortcut: "Ctrl+Shift+F", onSelect: vi.fn() },
    { id: "diff", label: "Diff", category: "Panes", shortcut: "Ctrl+Shift+D", onSelect: vi.fn() },
  ];

  it("renders and filters items by typed query", () => {
    const onClose = vi.fn();
    render(<CommandPalette open onClose={onClose} items={items} t={t} />);

    expect(screen.getByText("New discussion")).toBeTruthy();
    expect(screen.getByText("Files")).toBeTruthy();
    expect(screen.getByText("Diff")).toBeTruthy();

    const input = screen.getByRole("combobox", { name: t("commandPalettePlaceholder") });
    fireEvent.change(input, { target: { value: "files" } });

    expect(screen.getByText("Files")).toBeTruthy();
    expect(screen.queryByText("Diff")).toBeNull();
    expect(screen.queryByText("New discussion")).toBeNull();
  });

  it("selects and executes an item on click", () => {
    const onSelect = vi.fn();
    const onClose = vi.fn();
    render(
      <CommandPalette
        open
        onClose={onClose}
        items={[{ id: "1", label: "Run test", category: "Actions", onSelect }]}
        t={t}
      />,
    );

    fireEvent.click(screen.getByText("Run test"));
    expect(onSelect).toHaveBeenCalledTimes(1);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("shows empty state when no commands match", () => {
    render(<CommandPalette open onClose={vi.fn()} items={items} initialQuery="xyznotfound" t={t} />);
    expect(screen.getByText(t("noCommandsFound"))).toBeTruthy();
  });
});

describe("the palette with the keyboard and a screen reader", () => {
  const items: PaletteItem[] = ["Files", "Diff"].map((label) => ({ id: label, label, category: "Panes", onSelect: vi.fn() }));

  it("names the highlighted command as the arrow keys move", () => {
    render(<CommandPalette open onClose={vi.fn()} items={items} t={t} />);
    const field = screen.getByRole("combobox");
    const highlighted = () => document.getElementById(field.getAttribute("aria-activedescendant")!)!;
    expect(highlighted()).toBe(screen.getByRole("option", { name: "Files" }));
    fireEvent.keyDown(field, { key: "ArrowDown" });
    expect(highlighted()).toBe(screen.getByRole("option", { name: "Diff" }));
    expect(highlighted().getAttribute("aria-selected")).toBe("true");
    expect(document.getElementById(field.getAttribute("aria-controls")!)).toBe(screen.getByRole("listbox"));

    fireEvent.change(field, { target: { value: "nothing like it" } });
    expect(field.getAttribute("aria-activedescendant")).toBeNull();
    expect(field.getAttribute("aria-expanded")).toBe("false");
  });

  it("keeps Tab inside, and gives the focus back when it closes", () => {
    const page = (open: boolean) => (
      <>
        <button>Behind</button>
        <CommandPalette open={open} onClose={vi.fn()} items={items} t={t} />
      </>
    );
    const { rerender } = render(page(false));
    const behind = screen.getByRole("button", { name: "Behind" });
    behind.focus();
    rerender(page(true));
    const field = screen.getByRole("combobox");
    expect(document.activeElement).toBe(field);
    for (const shiftKey of [false, true]) {
      // Nothing moves the focus in jsdom, so a Tab that isn't taken is one that would leave.
      expect(fireEvent.keyDown(field, { key: "Tab", shiftKey })).toBe(false);
      expect(document.activeElement).toBe(field);
    }
    rerender(page(false));
    expect(document.activeElement).toBe(behind);
  });

  it("closes only the dialog on top with Escape", () => {
    const [below, above] = [vi.fn(), vi.fn()];
    const page = (open: boolean) => (
      <>
        <ShortcutsSheet open onClose={below} t={t} />
        <CommandPalette open={open} onClose={above} items={items} t={t} />
      </>
    );
    const { rerender } = render(page(false));
    rerender(page(true));
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(above).toHaveBeenCalledTimes(1);
    expect(below).not.toHaveBeenCalled();
  });
});

describe("Sidebar palette trigger", () => {
  it("renders palette button in search row and opens palette", async () => {
    const { Sidebar } = await import("../app/Sidebar");
    const onOpenPalette = vi.fn();
    render(
      <Sidebar
        mode="chat"
        codeHome={false}
        activeWorkspaceId="w1"
        projects={[]}
        runningSessionIds={[]}
        sessions={[]}
        t={t}
        onSwitchMode={vi.fn()}
        onNewChat={vi.fn()}
        onNewProject={vi.fn()}
        onSelectChat={vi.fn()}
        onDeleteChat={vi.fn()}
        onOpenSettings={vi.fn()}
        onSelectWorkspace={vi.fn()}
        onRemoveWorkspace={vi.fn()}
        open={true}
        onToggleOpen={vi.fn()}
        onOpenPalette={onOpenPalette}
      />,
    );
    const trigger = screen.getByRole("button", { name: new RegExp(`^${t("search")}`) });
    expect(trigger).toBeTruthy();
    fireEvent.click(trigger);
    expect(onOpenPalette).toHaveBeenCalledTimes(1);
  });
});

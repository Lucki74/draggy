// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import Sidebar from "../app/Sidebar";
import { placeInWindow } from "../ui/float";
import { translations } from "../translations";
import type { ChatSession } from "../types";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const view = { width: 1000, height: 600 };
const menu = { width: 240, height: 350 };
const row = (top: number) => ({ top, bottom: top + 24, left: 230, right: 254 });

describe("placeInWindow", () => {
  it("opens below the row when the whole menu fits there", () => {
    expect(placeInWindow(row(100), menu, view, "end")).toEqual({ top: 130, left: 14, maxHeight: 584 });
  });

  it("opens upward when the room is above", () => {
    const place = placeInWindow(row(500), menu, view, "end");
    expect(place.top).toBe(500 - 6 - 350);
  });

  it("shifts into the window without a scrollbar when neither side has room but the window does", () => {
    const place = placeInWindow(row(300), menu, view, "end");
    expect(place.top).toBe(8);
    expect(place.maxHeight).toBeGreaterThanOrEqual(menu.height);
  });

  it("scrolls only in a window shorter than the menu, and stays inside it", () => {
    const short = { width: 1000, height: 300 };
    const place = placeInWindow(row(150), menu, short, "end");
    expect(place).toEqual({ top: 8, left: 14, maxHeight: 284 });
  });

  it("keeps a wide menu inside the window horizontally", () => {
    expect(placeInWindow(row(100), { width: 400, height: 100 }, view, "end").left).toBe(8);
    expect(placeInWindow({ ...row(100), left: 900, right: 924 }, { width: 400, height: 100 }, view, "start").left).toBe(592);
  });
});

const sessions = [{ id: "s1", title: "Fix crash on boot", updatedAt: Date.now(), messages: [], workspaceId: "", isGenerating: false }] as ChatSession[];

function openMenu() {
  render(
    <Sidebar
      mode="chat"
      codeHome={false}
      activeWorkspaceId=""
      projects={[]}
      runningSessionIds={[]}
      sessions={sessions}
      t={(k) => translations.en[k] || k}
      onSwitchMode={() => {}}
      onNewChat={() => {}}
      onNewProject={() => {}}
      onSelectChat={() => {}}
      onDeleteChat={() => {}}
      onExportChat={() => {}}
      onOpenSettings={() => {}}
      onSelectWorkspace={() => {}}
      onRemoveWorkspace={() => {}}
      open
      onToggleOpen={() => {}}
    />,
  );
  fireEvent.contextMenu(screen.getByText("Fix crash on boot"));
  return screen.getByRole("menu");
}

describe("Sidebar chat menu", () => {
  it("shows the whole session export label with no line under it", () => {
    openMenu();
    const item = screen.getByRole("menuitem", { name: translations.en.exportSession });
    const label = screen.getByText(translations.en.exportSession);
    expect(item.textContent).toBe(translations.en.exportSession);
    expect(label.className).not.toMatch(/truncate|ellipsis|line-clamp/);
  });

  it("has no exportSessionHint text left in any language", () => {
    for (const strings of Object.values(translations)) expect(strings).not.toHaveProperty("exportSessionHint");
  });

  it("opens upward from a row at the bottom of the window, with no height cap", () => {
    vi.spyOn(window, "innerHeight", "get").mockReturnValue(600);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const box = this.getAttribute("aria-label") === translations.en.sessionActions ? row(560) : row(0);
      return { ...box, x: box.left, y: box.top, width: 24, height: 24, toJSON: () => box } as DOMRect;
    });
    vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockImplementation(function (this: HTMLElement) {
      return this.getAttribute("role") === "menu" ? 350 : 0;
    });
    const list = openMenu();
    expect(list.style.top).toBe(`${560 - 6 - 350}px`);
    expect(list.className).not.toContain("max-h-96");
  });
});
